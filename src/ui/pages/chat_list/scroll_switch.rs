//! 滚到顶部/底部后继续滚动切换分组：过冲累计、阈值浮窗与切换冷却。

use super::metrics::{galley_w, paint_text};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use eframe::egui::{self, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};

// ── 滚到顶/底继续滚动切换分组 ─────────────────────────────

/// 阈值提示浮窗的渲染状态。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollSwitchVisual {
    /// +1 = 顶部（继续向上滚），-1 = 底部（继续向下滚）
    pub dir: i8,
    /// 0..=1，达到 1 即过阈值
    pub progress: f32,
    /// 弹入/弹出的显示进度
    pub show: f32,
    /// 将要切换到的分组下标
    pub target: usize,
    /// 触屏反向滑动导致的取消提示
    pub cancelled: bool,
    /// 当前是否是触屏累计（满阈值后提示“松开切换”）
    pub touch: bool,
    /// 触屏已松手，正在等最短可见时间走完
    pub release_pending: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollSwitchUpdate {
    /// 本帧真正要切换到的分组
    pub switch_to: Option<usize>,
    /// 浮窗应显示的状态
    pub visual: Option<ScrollSwitchVisual>,
}

/// 滚到顶/底后继续滚动：累计过冲量，达到阈值并停留一小段时间后切换。
#[derive(Default)]
pub struct ScrollFolderSwitch {
    acc: f32,
    dir: i8,
    target: Option<usize>,
    /// 当前累计使用的阈值（触屏和滚轮不同）
    threshold: f32,
    /// 本次累计来自触屏（松手才切换）
    touch_mode: bool,
    /// 触屏反向滑动已取消
    cancelled: bool,
    /// 触屏已松手，等待浮窗至少显示一小段时间再切换
    release_pending: bool,
    last_input: f64,
    full_since: Option<f64>,
    cooldown_until: f64,
    show: f32,
    /// 停手后先停留，再从这里开始把进度倒退完
    drain: Option<(f64, f32)>,
    /// 上一帧的滚动位置，用来判断“滚动前是不是已经在边缘”。
    last_offset: f32,
    last_max: f32,
    have_last: bool,
}

/// 滚轮/触控板的过冲阈值（pt）。
const SCROLL_SWITCH_THRESHOLD_WHEEL: f32 = 160.0;
/// 触屏手指的过冲阈值：高速滑动时也不该一帧就冲过去。
const SCROLL_SWITCH_THRESHOLD_TOUCH: f32 = 320.0;
/// 鼠标满阈值后停留多久再切换，给浮窗一个“满了”的确认感。
const SCROLL_SWITCH_FULL_HOLD: f64 = 0.30;
/// 浮窗至少显示这么久才允许切换；高速滑动/快速松手也会看到提示。
const SCROLL_SWITCH_MIN_VISIBLE: f64 = 0.22;
/// 停手后浮窗保持不动的时长，之后进度开始倒退。
const SCROLL_SWITCH_STOP_HOLD: f64 = 0.50;
/// 进度从当前值倒退到 0 的时长。
const SCROLL_SWITCH_DRAIN: f64 = 0.30;
/// 切换后的冷却，避免一次长滚连续跳多个分组。
const SCROLL_SWITCH_COOLDOWN: f64 = 0.45;

/// `update_impl` 的一帧输入（参数较多，收进结构体）。
#[derive(Clone, Copy, Default)]
pub(super) struct ScrollInput {
    pub(super) enabled: bool,
    pub(super) pointer_over_list: bool,
    pub(super) wheel_delta: f32,
    pub(super) touch_input: bool,
    pub(super) touch_released: bool,
}

/// `update_impl` 的滚动位置与分组信息（参数较多，收进结构体）。
#[derive(Clone, Copy, Default)]
pub(super) struct ScrollPos {
    pub(super) offset: f32,
    pub(super) max_offset: f32,
    pub(super) active: usize,
    pub(super) count: usize,
}

impl ScrollFolderSwitch {
    /// wheel_delta 使用 smooth_scroll_delta.y：正数 = 内容向下（向上滚），
    /// 负数 = 内容向上（向下滚）。
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        enabled: bool,
        pointer_over_list: bool,
        wheel_delta: f32,
        touch_input: bool,
        touch_released: bool,
        offset: f32,
        max_offset: f32,
        active: usize,
        count: usize,
        busy: bool,
    ) -> ScrollSwitchUpdate {
        let now = ctx.input(|i| i.time);
        let dt = ctx.input(|i| i.stable_dt).min(0.05);
        self.update_impl(
            ScrollInput {
                enabled,
                pointer_over_list,
                wheel_delta,
                touch_input,
                touch_released,
            },
            ScrollPos {
                offset,
                max_offset,
                active,
                count,
            },
            busy,
            now,
            dt,
            Some(ctx),
        )
    }

    pub(super) fn update_impl(
        &mut self,
        input: ScrollInput,
        pos: ScrollPos,
        busy: bool,
        now: f64,
        dt: f32,
        ctx: Option<&egui::Context>,
    ) -> ScrollSwitchUpdate {
        let ScrollInput {
            enabled,
            pointer_over_list,
            wheel_delta,
            touch_input,
            touch_released,
        } = input;
        let ScrollPos {
            offset,
            max_offset,
            active,
            count,
        } = pos;
        // 1) 触屏已经松手：等浮窗至少显示 MIN_VISIBLE，再切换。
        if self.release_pending && self.touch_mode {
            if let Some(target) = self.target {
                let armed = self.full_since.unwrap_or(now);
                if now - armed >= SCROLL_SWITCH_MIN_VISIBLE {
                    self.reset();
                    self.cooldown_until = now + SCROLL_SWITCH_COOLDOWN;
                    self.decay_show(false, dt);
                    return ScrollSwitchUpdate {
                        switch_to: Some(target),
                        visual: None,
                    };
                }
            } else {
                self.release_pending = false;
            }
        }

        // 2) 鼠标/滚轮保持原逻辑：满阈值后停留 FULL_HOLD 自动切换。
        //    触屏不在这里切，等手指松开（见 release_switch）。
        if let (Some(since), Some(target)) = (self.full_since, self.target) {
            if !self.touch_mode && now - since >= SCROLL_SWITCH_FULL_HOLD {
                self.reset();
                self.cooldown_until = now + SCROLL_SWITCH_COOLDOWN;
                self.decay_show(false, dt);
                return ScrollSwitchUpdate {
                    switch_to: Some(target),
                    visual: None,
                };
            }
        }

        let at_top = offset <= 1.0;
        let at_bottom = max_offset <= 1.0 || (max_offset - offset) <= 1.0;
        // 用“滚动前”的位置判断是否已经在边缘：一次大滚动刚到达顶部/底部时，
        // 这一帧的位移主要是在滚内容，不能整段算成过冲。
        let was_at_top = if self.have_last {
            self.last_offset <= 1.0
        } else {
            at_top
        };
        let was_at_bottom = if self.have_last {
            self.last_max <= 1.0 || (self.last_max - self.last_offset) <= 1.0
        } else {
            at_bottom
        };
        self.last_offset = offset;
        self.last_max = max_offset;
        self.have_last = true;
        let threshold = if touch_input {
            SCROLL_SWITCH_THRESHOLD_TOUCH
        } else {
            SCROLL_SWITCH_THRESHOLD_WHEEL
        };

        let can_accumulate = enabled
            && !busy
            && pointer_over_list
            && now >= self.cooldown_until
            && wheel_delta.abs() > 0.05;

        let mut dir = 0_i8;
        let mut target = None;
        if can_accumulate {
            if was_at_top && wheel_delta > 0.0 && active > 0 {
                dir = 1;
                target = Some(active - 1);
            } else if was_at_bottom && wheel_delta < 0.0 && active + 1 < count {
                dir = -1;
                target = Some(active + 1);
            }
        }

        if dir == 0 {
            // 没有新的有效过冲：只要方向没有反转、也没离开边缘，浮窗先保留。
            // 触屏满阈值后一直等到松手；未满时停手 0.5s 后倒退。
            let still_at_our_edge = (self.dir > 0 && at_top) || (self.dir < 0 && at_bottom);
            let reversed =
                (self.dir > 0 && wheel_delta < -0.05) || (self.dir < 0 && wheel_delta > 0.05);
            let cancel_now = self.touch_mode && self.acc > 0.0 && reversed && !self.cancelled;
            if cancel_now {
                // 触屏反向滑动：提示“已取消”，先停 0.5s 再倒退收起，不切换。
                self.cancelled = true;
                self.full_since = None;
                self.drain = Some((now + SCROLL_SWITCH_STOP_HOLD, self.acc));
            } else if !self.touch_mode && reversed {
                self.reset();
            } else if self.acc > 0.0 {
                if !enabled || busy || !pointer_over_list || !still_at_our_edge {
                    self.reset();
                } else if self.cancelled {
                    if let Some((start, from)) = self.drain {
                        let p = ((now - start) / SCROLL_SWITCH_DRAIN).clamp(0.0, 1.0) as f32;
                        self.acc = from * (1.0 - p);
                        if p >= 1.0 {
                            self.reset();
                        }
                    }
                } else if self.touch_mode && self.full_since.is_some() {
                    // 触屏已满阈值：等松手，不倒退
                } else if let Some((start, from)) = self.drain {
                    let p = ((now - start) / SCROLL_SWITCH_DRAIN).clamp(0.0, 1.0) as f32;
                    self.acc = from * (1.0 - p);
                    if p >= 1.0 {
                        self.reset();
                    }
                } else if now - self.last_input >= SCROLL_SWITCH_STOP_HOLD {
                    self.drain = Some((now, self.acc));
                }
            }
            self.decay_show(self.acc > 0.0, dt);
            self.repaint_if_needed(ctx);
            if let Some(target) = self.release_switch(touch_released, now, dt) {
                return ScrollSwitchUpdate {
                    switch_to: Some(target),
                    visual: None,
                };
            }
            return ScrollSwitchUpdate {
                switch_to: None,
                visual: self.visual(active),
            };
        }

        // 同一方向继续滚：取消倒退/取消态，接着累计。
        if self.cancelled || self.release_pending {
            self.reset();
        }
        self.drain = None;
        if self.dir != dir {
            self.acc = 0.0;
            self.dir = dir;
            self.target = target;
            self.threshold = threshold;
            self.touch_mode = touch_input;
            self.full_since = None;
        } else if self.acc <= 0.0 {
            self.target = target;
            self.threshold = threshold;
            self.touch_mode = touch_input;
            self.full_since = None;
        }
        if self.target != target {
            self.target = target;
            self.acc = 0.0;
            self.threshold = threshold;
            self.touch_mode = touch_input;
            self.full_since = None;
        }
        self.last_input = now;
        self.acc = (self.acc + wheel_delta.abs()).min(self.threshold.max(1.0) * 1.25);
        if self.acc >= self.threshold.max(1.0) {
            if self.full_since.is_none() {
                self.full_since = Some(now);
            }
        } else {
            self.full_since = None;
        }
        self.decay_show(true, dt);
        self.repaint_if_needed(ctx);
        if let Some(target) = self.release_switch(touch_released, now, dt) {
            return ScrollSwitchUpdate {
                switch_to: Some(target),
                visual: None,
            };
        }
        ScrollSwitchUpdate {
            switch_to: None,
            visual: self.visual(active),
        }
    }

    /// 触屏松手：只有已经满阈值且没取消才切换。
    fn release_switch(&mut self, released: bool, now: f64, dt: f32) -> Option<usize> {
        if !released || !self.touch_mode || self.cancelled {
            return None;
        }
        if self.full_since.is_none() || self.acc < self.threshold.max(1.0) {
            return None;
        }
        let target = self.target?;
        let armed = self.full_since.unwrap_or(now);
        if now - armed < SCROLL_SWITCH_MIN_VISIBLE {
            // 高速滑动时阈值可能瞬间就满了；先让浮窗露出来，过一小会再切。
            self.release_pending = true;
            return None;
        }
        self.reset();
        self.cooldown_until = now + SCROLL_SWITCH_COOLDOWN;
        self.decay_show(false, dt);
        Some(target)
    }

    fn visual(&self, active: usize) -> Option<ScrollSwitchVisual> {
        let target = self.target?;
        if self.acc <= 0.0 || target == active {
            return None;
        }
        Some(ScrollSwitchVisual {
            dir: self.dir,
            progress: (self.acc / self.threshold.max(1.0)).clamp(0.0, 1.0),
            show: self.show,
            target,
            cancelled: self.cancelled,
            touch: self.touch_mode,
            release_pending: self.release_pending,
        })
    }

    fn decay_show(&mut self, visible: bool, dt: f32) {
        let target = if visible { 1.0 } else { 0.0 };
        let factor = 1.0 - (-dt * 18.0).exp();
        self.show += (target - self.show) * factor;
        if self.show < 0.001 {
            self.show = 0.0;
        }
    }

    fn repaint_if_needed(&self, ctx: Option<&egui::Context>) {
        if self.show > 0.001 || self.acc > 0.0 {
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        }
    }

    fn reset(&mut self) {
        self.acc = 0.0;
        self.dir = 0;
        self.target = None;
        self.threshold = 0.0;
        self.touch_mode = false;
        self.cancelled = false;
        self.release_pending = false;
        self.full_since = None;
        self.drain = None;
    }
}

/// 画滚到顶/底时的阈值浮窗。list_rect 是列表视口，浮窗从视口上/下沿滑入。
pub fn scroll_switch_popup(
    ui: &mut Ui,
    list_rect: Rect,
    visual: ScrollSwitchVisual,
    target_name: &str,
) {
    if visual.show <= 0.001 {
        return;
    }
    let show = visual.show.clamp(0.0, 1.0);
    let eased = show * show * (3.0 - 2.0 * show);
    let width = 208.0_f32.min((list_rect.width() - 20.0).max(140.0));
    let height = 54.0;
    let gap = 10.0;
    let slide = (1.0 - eased) * (height + gap);
    let top = if visual.dir > 0 {
        list_rect.top() + gap - slide
    } else {
        list_rect.bottom() - gap - height + slide
    };
    let rect = Rect::from_center_size(
        Pos2::new(list_rect.center().x, top + height * 0.5),
        Vec2::new(width, height),
    );

    let mut overlay = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
    overlay.set_clip_rect(list_rect);
    overlay.set_opacity(eased);

    crate::ui::components::widgets::glass_shadow(&overlay, rect, 27.0);
    overlay
        .painter()
        .rect_filled(rect, 27.0, theme::glass_surface());
    overlay.painter().rect_stroke(
        rect,
        27.0,
        Stroke::new(1.0, theme::list_selected_border()),
        StrokeKind::Inside,
    );

    let icon_center = Pos2::new(rect.left() + 26.0, rect.top() + 24.0);
    overlay
        .painter()
        .circle_filled(icon_center, 13.0, theme::brand_soft());
    let icon = if visual.cancelled {
        Icon::Ban
    } else if visual.dir > 0 {
        Icon::ArrowUp
    } else {
        Icon::ArrowDown
    };
    icons::paint(
        &overlay,
        icon,
        Rect::from_center_size(icon_center, Vec2::splat(15.0)),
        if visual.cancelled {
            theme::text_muted()
        } else {
            theme::brand()
        },
    );

    let text_x = rect.left() + 46.0;
    let progress = visual.progress.clamp(0.0, 1.0);
    let title = if visual.cancelled {
        crate::i18n::tr_owned("StarsSubscriptionStatusCancelled")
    } else if progress >= 0.999 {
        if visual.touch && !visual.release_pending {
            crate::i18n::tr_owned("own.legacy.release_to_switch_045b6cbf")
        } else {
            crate::i18n::tr_owned("own.legacy.switching_e3551cfd")
        }
    } else if visual.dir > 0 {
        crate::i18n::tr_owned("own.legacy.keep_scrolling_up_e99d4062")
    } else {
        crate::i18n::tr_owned("own.legacy.keep_scrolling_down_ef7b3565")
    };
    paint_text(
        &overlay,
        Pos2::new(text_x, rect.top() + 9.0),
        &title,
        11.5,
        theme::text_primary(),
        width - 58.0,
    );
    let target_line = if visual.cancelled {
        crate::i18n::tr_owned("own.legacy.folder_unchanged_35257975")
    } else {
        crate::i18n::tr_owned("own.legacy.switch_to_target_name_e5fd50eb").replace("{target_name}", target_name)
    };
    paint_text(
        &overlay,
        Pos2::new(text_x, rect.top() + 26.0),
        &target_line,
        10.5,
        theme::text_muted(),
        if visual.cancelled {
            width - 58.0
        } else {
            width - 92.0
        },
    );
    if !visual.cancelled {
        let percent = format!("{:.0}%", progress * 100.0);
        let percent_w = galley_w(&overlay, &percent, 10.0);
        paint_text(
            &overlay,
            Pos2::new(rect.right() - 12.0 - percent_w, rect.top() + 26.0),
            &percent,
            10.0,
            theme::brand(),
            f32::INFINITY,
        );
    }

    // 进度条铺满弹窗底边，但按底部圆角裁剪，超出圆角的部分不画。
    let band = popup_bottom_band(rect, 3.0, 27.0);
    overlay.painter().add(egui::Shape::convex_polygon(
        band.clone(),
        theme::divider(),
        Stroke::NONE,
    ));
    if progress > 0.0 {
        let cut = rect.left() + rect.width() * progress;
        let clip = Rect::from_min_max(rect.left_top(), Pos2::new(cut, rect.bottom()));
        overlay
            .painter()
            .with_clip_rect(clip)
            .add(egui::Shape::convex_polygon(
                band,
                if visual.cancelled {
                    theme::text_faint()
                } else {
                    theme::brand()
                },
                Stroke::NONE,
            ));
    }
}

/// 弹窗底部的一条带状区域，左右边界跟着底部圆角走；用来裁剪全宽进度条。
fn popup_bottom_band(rect: Rect, height: f32, radius: f32) -> Vec<Pos2> {
    let bottom = rect.bottom();
    let top = (bottom - height).max(rect.top());
    let radius = radius.min(rect.height() * 0.5).max(0.0);
    let center_y = bottom - radius;
    let inset = |y: f32| {
        let dy = (y - center_y).clamp(-radius, radius);
        radius - (radius * radius - dy * dy).max(0.0).sqrt()
    };
    let h = (bottom - top).max(0.1);
    let mut pts = Vec::with_capacity(20);
    pts.push(Pos2::new(rect.left() + inset(top), top));
    pts.push(Pos2::new(rect.right() - inset(top), top));
    for i in 1..=6 {
        let y = top + h * (i as f32 / 6.0);
        pts.push(Pos2::new(rect.right() - inset(y), y));
    }
    pts.push(Pos2::new(rect.left() + inset(bottom), bottom));
    for i in (1..6).rev() {
        let y = top + h * (i as f32 / 6.0);
        pts.push(Pos2::new(rect.left() + inset(y), y));
    }
    pts
}
