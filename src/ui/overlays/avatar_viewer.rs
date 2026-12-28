//! 资料页头像查看器：深色底、居中大图、左下计数与名称日期、右下缩放、左右切换。
//!
//! 交互与常见桌面图片查看器一致：滚轮上 / 下切上一张 / 下一张（一次一格），
//! Ctrl+滚轮或捏合缩放，方向键切换，Esc 关闭，双击图片在 1x / 2x 间切换。
//! 控制层 1.5 秒无操作后淡出，指针移动或按键重新出现。

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Sense, Ui, Vec2,
};

const CONTROLS_TIMEOUT: Duration = Duration::from_millis(1500);
const CONTROLS_FADE_SECONDS: f32 = 0.18;
const IMAGE_FADE_SECONDS: f32 = 0.14;
const MIN_ZOOM: f32 = 1.0;
const MAX_ZOOM: f32 = 4.0;
const ZOOM_STEP: f32 = 0.5;
const WHEEL_STEP: f32 = 20.0;
const TOP_BAR_H: f32 = 48.0;
const BOTTOM_BAR_H: f32 = 64.0;
const SWIPE_COMMIT: f32 = 64.0;

/// 资料页头像查看器的视图状态（缩放、控制层显隐、淡入淡出）。
#[derive(Clone)]
pub struct AvatarViewerUi {
    controls_visible: bool,
    controls_alpha: f32,
    last_interaction: Option<Instant>,
    pub fullscreen: bool,
    zoom: f32,
    offset: Vec2,
    fade_start: Option<Instant>,
    last_index: usize,
    last_total: usize,
    wheel_accum: f32,
    swipe_dx: f32,
}

impl Default for AvatarViewerUi {
    fn default() -> Self {
        Self {
            controls_visible: true,
            controls_alpha: 1.0,
            last_interaction: Some(Instant::now()),
            fullscreen: false,
            zoom: MIN_ZOOM,
            offset: Vec2::ZERO,
            fade_start: None,
            last_index: 0,
            last_total: 0,
            wheel_accum: 0.0,
            swipe_dx: 0.0,
        }
    }
}

impl AvatarViewerUi {
    pub fn open(&mut self) {
        *self = Self::default();
    }

    pub fn is_animating(&self) -> bool {
        let target = if self.controls_visible { 1.0 } else { 0.0 };
        (self.controls_alpha - target).abs() > 0.001
            || self
                .fade_start
                .is_some_and(|start| start.elapsed().as_secs_f32() < IMAGE_FADE_SECONDS)
    }

    fn touch(&mut self, now: Instant) {
        self.controls_visible = true;
        self.last_interaction = Some(now);
    }
}

/// 查看器一帧的只读快照。
pub struct AvatarViewData<'a> {
    pub title: &'a str,
    pub date: &'a str,
    pub index: usize,
    pub total: usize,
    pub texture: Option<&'a egui::TextureHandle>,
    /// 当前头像（动态头像用它自己的播放器绘制）。
    pub photo: Option<&'a crate::store::models::AvatarPhoto>,
    /// 当前头像带动态版本：优先用头像播放器循环播放，静态图只作兜底。
    pub animated: bool,
    pub error: Option<&'a str>,
    pub loading_style: crate::settings::LoadingStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarViewerAction {
    Close,
    Previous,
    Next,
    Retry,
    Fullscreen(bool),
}

fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    let alpha = (alpha.clamp(0.0, 1.0) * f32::from(color.a())).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

fn fit_rect(stage: Rect, size: (i32, i32)) -> Rect {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let ratio = w / h;
    let mut out = stage;
    if stage.width() / stage.height().max(1.0) > ratio {
        out.set_width(stage.height() * ratio);
    } else {
        out.set_height(stage.width() / ratio);
    }
    Rect::from_center_size(stage.center(), out.size())
}

fn clamp_offset(stage: Rect, base: Rect, zoom: f32, offset: Vec2) -> Vec2 {
    let zoomed = base.size() * zoom;
    let max_x = ((zoomed.x - stage.width()) * 0.5).max(0.0);
    let max_y = ((zoomed.y - stage.height()) * 0.5).max(0.0);
    Vec2::new(offset.x.clamp(-max_x, max_x), offset.y.clamp(-max_y, max_y))
}

fn zoom_at(
    stage: Rect,
    base: Rect,
    old_zoom: f32,
    old_offset: Vec2,
    new_zoom: f32,
    pointer: Option<Pos2>,
) -> (f32, Vec2) {
    let new_zoom = new_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    if (new_zoom - old_zoom).abs() < 0.0001 {
        return (old_zoom, old_offset);
    }
    let old_center = base.center() + old_offset;
    let pivot = pointer.unwrap_or_else(|| stage.center());
    let new_center = pivot + (old_center - pivot) * (new_zoom / old_zoom);
    let offset = new_center - base.center();
    (new_zoom, clamp_offset(stage, base, new_zoom, offset))
}

/// 绘制头像查看器并返回本帧动作。
pub fn show(
    ui: &mut Ui,
    view: &AvatarViewData<'_>,
    state: &mut AvatarViewerUi,
) -> Vec<AvatarViewerAction> {
    let mut actions = Vec::new();
    let ctx = ui.ctx().clone();
    let screen = ctx.viewport_rect();
    let safe = crate::ui::safe_area_rect(&ctx, screen);
    let now = Instant::now();
    let dt = ctx.input(|input| input.stable_dt).clamp(0.0, 0.1);
    let pointer_pos = ctx.input(|input| input.pointer.hover_pos());
    let pointer_down = ctx.input(|input| input.pointer.any_down());
    let pointer_moved = ctx.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::PointerMoved(_)))
    });

    if view.index != state.last_index || view.total != state.last_total {
        state.last_index = view.index;
        state.last_total = view.total;
        state.zoom = MIN_ZOOM;
        state.offset = Vec2::ZERO;
        state.wheel_accum = 0.0;
        state.swipe_dx = 0.0;
        state.fade_start = Some(now);
    }

    if pointer_moved {
        state.touch(now);
    }
    if pointer_pos.is_none() {
        state.controls_visible = false;
        state.last_interaction = None;
    } else if state.controls_visible
        && !pointer_down
        && state
            .last_interaction
            .is_some_and(|at| at.elapsed() >= CONTROLS_TIMEOUT)
    {
        state.controls_visible = false;
    }
    let target_alpha = if state.controls_visible { 1.0 } else { 0.0 };
    if (state.controls_alpha - target_alpha).abs() > 0.001 {
        let step = (dt / CONTROLS_FADE_SECONDS).max(0.01);
        state.controls_alpha = (state.controls_alpha
            + (target_alpha - state.controls_alpha).clamp(-step, step))
        .clamp(0.0, 1.0);
    }

    let narrow = screen.width() < 520.0;
    let side_pad = if narrow { 8.0 } else { 24.0 };
    let stage = Rect::from_min_max(
        Pos2::new(safe.left() + side_pad, safe.top() + TOP_BAR_H),
        Pos2::new(safe.right() - side_pad, safe.bottom() - BOTTOM_BAR_H),
    );

    let image_size = view.texture.map(|texture| {
        (
            texture.resolution()[0] as i32,
            texture.resolution()[1] as i32,
        )
    });
    let base = image_size.map(|size| fit_rect(stage, size));
    let zoomed = base
        .map(|base| Rect::from_center_size(base.center() + state.offset, base.size() * state.zoom));

    // ── 键盘 ────────────────────────────────────────────────
    let mut key_used = false;
    if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        key_used = true;
        actions.push(AvatarViewerAction::Close);
    }
    if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)) {
        key_used = true;
        if view.index > 0 {
            actions.push(AvatarViewerAction::Previous);
        }
    }
    if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)) {
        key_used = true;
        if view.index + 1 < view.total {
            actions.push(AvatarViewerAction::Next);
        }
    }
    if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F)) {
        key_used = true;
        state.fullscreen = !state.fullscreen;
        actions.push(AvatarViewerAction::Fullscreen(state.fullscreen));
    }
    if key_used {
        state.touch(now);
    }

    // ── 滚轮：普通滚轮翻页，Ctrl+滚轮 / 捏合缩放 ──────────────
    let over_window = pointer_pos.is_some_and(|pos| screen.contains(pos));
    if over_window {
        let (wheel_vec, smooth_vec, modifiers, zoom_delta) = ctx.input(|input| {
            let mut wheel_vec = Vec2::ZERO;
            for event in &input.events {
                if let egui::Event::MouseWheel { delta, .. } = event {
                    wheel_vec += *delta;
                }
            }
            (
                wheel_vec,
                input.smooth_scroll_delta,
                input.modifiers,
                input.zoom_delta(),
            )
        });
        let pinching = (zoom_delta - 1.0).abs() > 0.001;
        if modifiers.ctrl || modifiers.command || pinching {
            if let Some(base) = base {
                let factor = if pinching {
                    zoom_delta
                } else {
                    (wheel_vec.y * 0.0022).exp()
                };
                if (factor - 1.0).abs() > 0.001 {
                    let (zoom, offset) = zoom_at(
                        stage,
                        base,
                        state.zoom,
                        state.offset,
                        state.zoom * factor,
                        pointer_pos,
                    );
                    state.zoom = zoom;
                    state.offset = offset;
                    state.touch(now);
                }
            }
        } else if !modifiers.alt && !modifiers.shift {
            let delta = if wheel_vec.y.abs() > 0.01 {
                wheel_vec.y
            } else {
                smooth_vec.y
            };
            if delta.abs() > 0.01 {
                if state.wheel_accum != 0.0 && state.wheel_accum.signum() != delta.signum() {
                    state.wheel_accum = 0.0;
                }
                state.wheel_accum += delta;
                if state.wheel_accum.abs() >= WHEEL_STEP {
                    // 向上滚 = 上一张，向下滚 = 下一张；到头不循环。
                    let direction = if state.wheel_accum > 0.0 { -1 } else { 1 };
                    state.wheel_accum = 0.0;
                    if direction < 0 {
                        if view.index > 0 {
                            actions.push(AvatarViewerAction::Previous);
                        }
                    } else if view.index + 1 < view.total {
                        actions.push(AvatarViewerAction::Next);
                    }
                    state.touch(now);
                }
            }
        }
    }

    let image_alpha = state
        .fade_start
        .map(|start| (start.elapsed().as_secs_f32() / IMAGE_FADE_SECONDS).clamp(0.0, 1.0))
        .unwrap_or(1.0);
    if image_alpha >= 1.0 {
        state.fade_start = None;
    }

    egui::Area::new(egui::Id::unique("tdeeeg-avatar-viewer"))
        .fixed_pos(screen.min)
        .order(egui::Order::Foreground)
        .show(&ctx, |ui| {
            ui.set_clip_rect(screen);
            ui.set_min_size(screen.size());

            let backdrop = if state.fullscreen {
                crate::theme::avatar_viewer_backdrop_fullscreen()
            } else {
                crate::theme::avatar_viewer_backdrop()
            };
            ui.painter()
                .rect_filled(screen, CornerRadius::ZERO, backdrop);

            let background = ui.interact(
                screen,
                egui::Id::unique("tdeeeg-avatar-viewer-bg"),
                Sense::click(),
            );

            let mut drew_image = false;
            if let Some(zoomed_rect) = zoomed {
                if view.animated {
                    if let Some(photo) = view.photo {
                        ui.scope(|ui| {
                            ui.multiply_opacity(image_alpha);
                            drew_image = crate::ui::components::avatars::paint(
                                ui,
                                zoomed_rect,
                                "",
                                0,
                                Some(photo),
                                0,
                                false,
                                crate::tdlib::queue::Priority::High,
                            );
                        });
                    }
                }
                if !drew_image {
                    if let Some(texture) = view.texture {
                        let tint = Color32::from_rgba_unmultiplied(
                            255,
                            255,
                            255,
                            (image_alpha * 255.0).round().clamp(0.0, 255.0) as u8,
                        );
                        ui.painter().image(
                            texture.id(),
                            zoomed_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            tint,
                        );
                        drew_image = true;
                    }
                }
                let image_rect = zoomed_rect.intersect(screen);
                let image = ui.interact(
                    image_rect,
                    egui::Id::unique("tdeeeg-avatar-viewer-image"),
                    Sense::click_and_drag(),
                );
                if state.zoom > MIN_ZOOM + 0.001 {
                    if image.dragged() {
                        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                        let delta = ui.input(|input| input.pointer.delta());
                        if let Some(base) = base {
                            state.offset =
                                clamp_offset(stage, base, state.zoom, state.offset + delta);
                        }
                    } else if image.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::Grab);
                    }
                } else if image.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::Default);
                }
                if image.double_clicked() {
                    if let Some(base) = base {
                        let target = if state.zoom > MIN_ZOOM + 0.001 {
                            MIN_ZOOM
                        } else {
                            2.0
                        };
                        let (zoom, offset) = zoom_at(
                            stage,
                            base,
                            state.zoom,
                            state.offset,
                            target,
                            image.interact_pointer_pos(),
                        );
                        state.zoom = zoom;
                        state.offset = offset;
                        state.touch(now);
                    }
                }
                // 触控：未放大时左右滑切上一张 / 下一张。
                if crate::ui::components::touch::touch_in_frame(&ctx)
                    && state.zoom <= MIN_ZOOM + 0.001
                {
                    if image.dragged() {
                        state.swipe_dx += ui.input(|input| input.pointer.delta()).x;
                    }
                    if image.drag_stopped() {
                        let dx = state.swipe_dx;
                        state.swipe_dx = 0.0;
                        if dx.abs() >= SWIPE_COMMIT {
                            if dx < 0.0 && view.index + 1 < view.total {
                                actions.push(AvatarViewerAction::Next);
                            } else if dx > 0.0 && view.index > 0 {
                                actions.push(AvatarViewerAction::Previous);
                            }
                            state.touch(now);
                        }
                    }
                } else {
                    state.swipe_dx = 0.0;
                }
            }
            if !drew_image {
                if let Some(error) = view.error {
                    let center = stage.center();
                    ui.painter().text(
                        center - Vec2::new(0.0, 22.0),
                        Align2::CENTER_CENTER,
                        error,
                        FontId::proportional(14.0),
                        crate::theme::avatar_viewer_foreground(),
                    );
                    let retry = Rect::from_center_size(
                        center + Vec2::new(0.0, 18.0),
                        Vec2::new(88.0, 34.0),
                    );
                    let response = ui
                        .interact(
                            retry,
                            egui::Id::unique("tdeeeg-avatar-viewer-retry"),
                            Sense::click(),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand);
                    ui.painter().rect_filled(
                        retry,
                        CornerRadius::same(8),
                        crate::theme::avatar_viewer_hover(),
                    );
                    ui.painter().text(
                        retry.center(),
                        Align2::CENTER_CENTER,
                        crate::i18n::tr("Retry", "重试"),
                        FontId::proportional(13.0),
                        crate::theme::avatar_viewer_foreground(),
                    );
                    if response.clicked() {
                        state.touch(now);
                        actions.push(AvatarViewerAction::Retry);
                    }
                } else {
                    let spinner = Rect::from_center_size(stage.center(), Vec2::splat(40.0));
                    crate::ui::components::widgets::spinner_styled_at(
                        ui,
                        spinner,
                        view.loading_style,
                    );
                }
            }

            let controls = state.controls_alpha;
            if controls > 0.01 {
                // 左上返回。
                let back = Rect::from_min_size(safe.min, Vec2::new(48.0, 40.0));
                let back_resp = ui
                    .interact(
                        back,
                        egui::Id::unique("tdeeeg-avatar-viewer-back"),
                        Sense::click(),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                if back_resp.hovered() {
                    ui.painter().rect_filled(
                        back,
                        CornerRadius::same(8),
                        with_alpha(crate::theme::avatar_viewer_hover(), controls),
                    );
                }
                crate::ui::components::icons::paint(
                    ui,
                    crate::ui::components::icons::Icon::ArrowLeft,
                    Rect::from_center_size(back.center(), Vec2::splat(20.0)),
                    with_alpha(crate::theme::avatar_viewer_icon(), controls),
                );
                if back_resp.clicked() {
                    actions.push(AvatarViewerAction::Close);
                }

                // 左右切换：只有存在上一张 / 下一张时才响应。
                if view.total > 1 {
                    let prev_rect = Rect::from_center_size(
                        Pos2::new(safe.left() + 26.0, safe.center().y),
                        Vec2::splat(44.0),
                    );
                    let next_rect = Rect::from_center_size(
                        Pos2::new(safe.right() - 26.0, safe.center().y),
                        Vec2::splat(44.0),
                    );
                    let prev_enabled = view.index > 0;
                    let next_enabled = view.index + 1 < view.total;
                    let prev = ui
                        .interact(
                            prev_rect,
                            egui::Id::unique("tdeeeg-avatar-viewer-prev"),
                            if prev_enabled {
                                Sense::click()
                            } else {
                                Sense::hover()
                            },
                        )
                        .on_hover_cursor(if prev_enabled {
                            CursorIcon::PointingHand
                        } else {
                            CursorIcon::Default
                        });
                    if prev.hovered() && prev_enabled {
                        ui.painter().rect_filled(
                            prev_rect,
                            CornerRadius::same(8),
                            with_alpha(crate::theme::avatar_viewer_hover(), controls),
                        );
                    }
                    crate::ui::components::icons::paint(
                        ui,
                        crate::ui::components::icons::Icon::ChevronLeft,
                        Rect::from_center_size(prev_rect.center(), Vec2::splat(22.0)),
                        with_alpha(
                            if prev_enabled {
                                crate::theme::avatar_viewer_icon()
                            } else {
                                crate::theme::avatar_viewer_icon_disabled()
                            },
                            controls,
                        ),
                    );
                    if prev_enabled && prev.clicked() {
                        actions.push(AvatarViewerAction::Previous);
                    }

                    let next = ui
                        .interact(
                            next_rect,
                            egui::Id::unique("tdeeeg-avatar-viewer-next"),
                            if next_enabled {
                                Sense::click()
                            } else {
                                Sense::hover()
                            },
                        )
                        .on_hover_cursor(if next_enabled {
                            CursorIcon::PointingHand
                        } else {
                            CursorIcon::Default
                        });
                    if next.hovered() && next_enabled {
                        ui.painter().rect_filled(
                            next_rect,
                            CornerRadius::same(8),
                            with_alpha(crate::theme::avatar_viewer_hover(), controls),
                        );
                    }
                    crate::ui::components::icons::paint(
                        ui,
                        crate::ui::components::icons::Icon::ChevronRight,
                        Rect::from_center_size(next_rect.center(), Vec2::splat(22.0)),
                        with_alpha(
                            if next_enabled {
                                crate::theme::avatar_viewer_icon()
                            } else {
                                crate::theme::avatar_viewer_icon_disabled()
                            },
                            controls,
                        ),
                    );
                    if next_enabled && next.clicked() {
                        actions.push(AvatarViewerAction::Next);
                    }
                }

                // 左下：计数 / 名称 / 日期。
                let text_left = safe.left() + 12.0;
                let line2_y = safe.bottom() - 26.0;
                if view.total > 1 {
                    ui.painter().text(
                        Pos2::new(text_left, safe.bottom() - 50.0),
                        Align2::LEFT_CENTER,
                        format!("{}/{}", view.index + 1, view.total),
                        crate::theme::bold_font(15.0),
                        with_alpha(crate::theme::avatar_viewer_foreground(), controls),
                    );
                }
                let mut x = text_left;
                if !view.title.is_empty() {
                    let color = with_alpha(crate::theme::avatar_viewer_foreground(), controls);
                    let galley = ui.painter().layout_no_wrap(
                        view.title.to_owned(),
                        FontId::proportional(13.0),
                        color,
                    );
                    ui.painter().galley(
                        Pos2::new(x, line2_y - galley.size().y * 0.5),
                        galley.clone(),
                        color,
                    );
                    x += galley.size().x + 8.0;
                }
                if !view.date.is_empty() {
                    ui.painter().text(
                        Pos2::new(x, line2_y),
                        Align2::LEFT_CENTER,
                        view.date,
                        FontId::proportional(12.0),
                        with_alpha(crate::theme::avatar_viewer_secondary(), controls),
                    );
                }

                // 右下：缩小 / 放大。
                if view.texture.is_some() || view.animated {
                    let center_y = safe.bottom() - 36.0;
                    let zoom_in_rect = Rect::from_center_size(
                        Pos2::new(safe.right() - 28.0, center_y),
                        Vec2::splat(40.0),
                    );
                    let zoom_out_rect = Rect::from_center_size(
                        Pos2::new(safe.right() - 72.0, center_y),
                        Vec2::splat(40.0),
                    );
                    let can_in = state.zoom < MAX_ZOOM - 0.001;
                    let can_out = state.zoom > MIN_ZOOM + 0.001;
                    let zin = ui
                        .interact(
                            zoom_in_rect,
                            egui::Id::unique("tdeeeg-avatar-viewer-zoom-in"),
                            if can_in {
                                Sense::click()
                            } else {
                                Sense::hover()
                            },
                        )
                        .on_hover_cursor(if can_in {
                            CursorIcon::PointingHand
                        } else {
                            CursorIcon::Default
                        });
                    if zin.hovered() && can_in {
                        ui.painter().rect_filled(
                            zoom_in_rect,
                            CornerRadius::same(8),
                            with_alpha(crate::theme::avatar_viewer_hover(), controls),
                        );
                    }
                    crate::ui::components::icons::paint(
                        ui,
                        crate::ui::components::icons::Icon::ZoomIn,
                        Rect::from_center_size(zoom_in_rect.center(), Vec2::splat(18.0)),
                        with_alpha(
                            if can_in {
                                crate::theme::avatar_viewer_icon()
                            } else {
                                crate::theme::avatar_viewer_icon_disabled()
                            },
                            controls,
                        ),
                    );
                    if can_in && zin.clicked() {
                        if let Some(base) = base {
                            let (zoom, offset) = zoom_at(
                                stage,
                                base,
                                state.zoom,
                                state.offset,
                                state.zoom + ZOOM_STEP,
                                None,
                            );
                            state.zoom = zoom;
                            state.offset = offset;
                            state.touch(now);
                        }
                    }

                    let zout = ui
                        .interact(
                            zoom_out_rect,
                            egui::Id::unique("tdeeeg-avatar-viewer-zoom-out"),
                            if can_out {
                                Sense::click()
                            } else {
                                Sense::hover()
                            },
                        )
                        .on_hover_cursor(if can_out {
                            CursorIcon::PointingHand
                        } else {
                            CursorIcon::Default
                        });
                    if zout.hovered() && can_out {
                        ui.painter().rect_filled(
                            zoom_out_rect,
                            CornerRadius::same(8),
                            with_alpha(crate::theme::avatar_viewer_hover(), controls),
                        );
                    }
                    crate::ui::components::icons::paint(
                        ui,
                        crate::ui::components::icons::Icon::ZoomOut,
                        Rect::from_center_size(zoom_out_rect.center(), Vec2::splat(18.0)),
                        with_alpha(
                            if can_out {
                                crate::theme::avatar_viewer_icon()
                            } else {
                                crate::theme::avatar_viewer_icon_disabled()
                            },
                            controls,
                        ),
                    );
                    if can_out && zout.clicked() {
                        if let Some(base) = base {
                            let (zoom, offset) = zoom_at(
                                stage,
                                base,
                                state.zoom,
                                state.offset,
                                state.zoom - ZOOM_STEP,
                                None,
                            );
                            state.zoom = zoom;
                            state.offset = offset;
                            state.touch(now);
                        }
                    }
                }
            }

            // 点图片以外的空白处关闭；图片上的点击由图片自身处理（双击缩放）。
            if background.clicked()
                && !image_rect_contains(zoomed, background.interact_pointer_pos())
            {
                actions.push(AvatarViewerAction::Close);
            }
        });

    if state.is_animating() || !actions.is_empty() {
        ctx.request_repaint();
    } else {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    actions
}

fn image_rect_contains(image: Option<Rect>, pos: Option<Pos2>) -> bool {
    match (image, pos) {
        (Some(rect), Some(pos)) => rect.contains(pos),
        _ => false,
    }
}
