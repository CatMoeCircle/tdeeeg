//! 舞台绘制：视频/音频全屏舞台、图片缩放平移舞台与底部说明卡片。

use super::gesture::{
    album_layout, clamp_pan_offset, dismiss_backdrop_alpha, dismiss_scale, fit_inside,
    interpolate_album_layout, rubber_band, scroll_zoom_factor, volume_step, zoom_around,
    zoomed_rect, AlbumLayoutItem, HoldAction, HoldSample, KeyHoldAction, KeyHoldSample, Motion,
    ZoomMotion, HOLD_RATE,
};
use super::immersive::draw_immersive_controls;
use super::state::{
    ui_hold, zoom_after_scroll, Action, AlbumMediaKind, ImageAction, ImageAlbum, ImageSwitch,
    ImageTouch, ImageTouchAxis, ImageView, ImageViewerState, PendingImageSwitch, View,
    ViewerState, IDLE_TIMEOUT, MIN_ZOOM,
};
use super::toolbar::{
    circle_button, circle_button_sized, draw_controls, format_rate, stage_button,
};
use crate::ui::components::page_swipe::{
    self, ease_out_quint, Axis, VelocityTracker, TOUCH_SLOP_PX,
};
use crate::theme;
use crate::ui::components::{avatars, icons, widgets};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind,
    TouchPhase, Ui, Vec2,
};
use std::sync::Arc;
use std::time::Duration;

/// Android 直出：把解码线程刚上屏的 Surface 帧用外部纹理画到给定矩形上。
///
/// 画面在 paint callback 里取（updateTexImage 必须跑在持有纹理的 GL 线程上），
/// 不经过 egui 的纹理上传，所以 CPU 侧完全没有 4K 像素搬运。
fn draw_gpu_video(ui: &Ui, rect: Rect) {
    #[cfg(target_os = "android")]
    {
        let Some(surface) = crate::tdlib::media::android_surface::active() else {
            return;
        };
        let callback = egui_glow::CallbackFn::new(move |info, painter| {
            if let Err(error) = surface.paint(&info, painter) {
                crate::tdlib::media::android_surface::report_paint_error(&error);
            }
        });
        ui.painter()
            .add(egui::Shape::Callback(egui::PaintCallback {
                rect,
                callback: Arc::new(callback),
            }));
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (ui, rect);
    }
}

/// 说明卡片内边距（左右 16 / 上下 8）。
const CAPTION_PAD: Vec2 = Vec2::new(16.0, 8.0);
/// 说明卡片最大宽度：照片模式是 `max-w-full`（居中 flex 区），这里按文章正文带收口。
pub(super) const CAPTION_MAX_W: f32 = 560.0;
/// 说明文字字号。
const CAPTION_TEXT_SIZE: f32 = 14.0;

/// 顶部信息卡（经典 / 沉浸两种样式共用的左上角卡片）布局常量。
/// 信息卡距屏幕左右两侧的边距。
const HEADER_MARGIN_X: f32 = 12.0;
/// 信息卡距安全区顶部的间距：Android 竖屏 chrome 顶部已含状态栏稳定高度，
/// 6pt 让卡片贴近状态栏下沿但不压住图标；桌面 chrome 顶为 0 时也保留 6pt 不贴边。
pub(super) const HEADER_MARGIN_TOP: f32 = 6.0;
const HEADER_RADIUS: u8 = 10;
const HEADER_MIN_H: f32 = 44.0;
const HEADER_VERTICAL_PAD: f32 = 6.0;
const HEADER_PAD_LEFT: f32 = 6.0;
const HEADER_PAD_RIGHT: f32 = 10.0;
const HEADER_CLOSE: f32 = 32.0;
const HEADER_CLOSE_GAP: f32 = 6.0;
const HEADER_ARROW: f32 = 22.0;
const HEADER_ARROW_GAP: f32 = 4.0;
const HEADER_TITLE_SIZE: f32 = 13.0;
const HEADER_META_SIZE: f32 = 10.5;
/// 折叠时主 / 副标题单行文字的最大宽度。
const HEADER_COLLAPSED_TEXT_MAX_W: f32 = 280.0;
/// 展开后的整张卡片最大宽度。
pub(super) const HEADER_EXPANDED_MAX_W: f32 = 420.0;
/// 展开后正文视口的最大高度；超出后在卡片内纵向滚动。
pub(super) const HEADER_EXPANDED_MAX_H: f32 = 180.0;

/// 查看器底色：Android 全屏模式用不透明底，桌面保持半透明压暗（黑 70%）。
fn backdrop_fill() -> Color32 {
    if cfg!(target_os = "android") {
        theme::viewer_backdrop_solid()
    } else {
        theme::viewer_backdrop()
    }
}

/// 顶部信息卡 / 控制条使用的安全区矩形：避开状态栏、刘海与底部手势条 / 导航栏
///（Android edge-to-edge 下窗口铺满全屏，系统栏是透明的，UI 需要自己让位）。
fn chrome_rect(ctx: &egui::Context, screen: Rect) -> Rect {
    crate::ui::safe_area_rect(ctx, screen)
}

pub fn show(ui: &mut Ui, view: &View, state: &mut ViewerState) -> Vec<Action> {
    let mut actions = Vec::new();
    let screen = ui.ctx().viewport_rect();
    let chrome = chrome_rect(ui.ctx(), screen);
    // 鼠标静止时点击不会产生 PointerMoved；用帧开始时的可见性判断这次
    // 空白点击是「收起面板」还是「唤出面板」，避免隐藏状态被同帧事件提前改写。
    let ui_was_visible = state.ui_visible;

    // 仅非触摸来源的 PointerMoved（桌面鼠标悬停）才唤出控制层。Android 真机触摸按下帧
    // winit/egui-winit 会合成 Touch(Start) + PointerMoved + PointerButton(pressed)：若把它
    // 当悬停，会在按下时就把隐藏的控制层唤出，松手 clicked 又按「已可见」把它藏回去
    //（按下显示、松手消失）。触摸拖动产生的 PointerMoved 同样不算 hover。
    let pointer_moved = ui.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::PointerMoved(_)))
    });
    if pointer_moved && !crate::ui::components::touch::touch_in_frame(ui.ctx()) {
        state.touch();
    }
    if state.ui_visible
        && !ui_hold()
        && !state.menu_open()
        && !state.header_expanded
        && !state.scrubbing
        && state
            .last_interaction
            .is_some_and(|at| at.elapsed() >= IDLE_TIMEOUT)
    {
        state.ui_visible = false;
    }

    // Keyboard shortcuts. Every key is consumed exactly once, by its own handler.
    // The previous implementation consumed all shortcuts in a "did the user interact"
    // probe before the handlers ran, so Escape / Space / M / F / arrows never fired.
    let mut shortcut_used = false;
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        shortcut_used = true;
        if state.menu_open() {
            state.close_menus();
        } else {
            actions.push(Action::Close);
        }
    }
    if view.video
        && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Space))
    {
        shortcut_used = true;
        actions.push(Action::Toggle);
    }
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::M)) {
        shortcut_used = true;
        actions.push(Action::Mute);
    }
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F)) {
        shortcut_used = true;
        state.fullscreen = !state.fullscreen;
        actions.push(Action::Fullscreen(state.fullscreen));
    }
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)) {
        shortcut_used = true;
        actions.push(Action::Previous);
    }
    if view.video {
        // 键鼠模式的 → 键：短按切下一条（抬手时才算，避免长按误切）；长按 0.5s 临时 2x。
        let (now, fresh_press, released, down) = ui.input(|input| {
            let fresh_press = input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::ArrowRight,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if modifiers.matches_logically(egui::Modifiers::NONE)
                )
            });
            let released = input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::ArrowRight,
                        pressed: false,
                        ..
                    }
                )
            });
            (
                input.time,
                fresh_press,
                released,
                input.key_down(egui::Key::ArrowRight),
            )
        });
        // 与旧快捷键一致：消费所有右方向键按下（含自动重复），只让首次按下进入状态机。
        ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight));
        let sample = KeyHoldSample {
            now,
            pressed: fresh_press,
            released,
            down,
            allow_start: !state.hold.is_busy(),
            rate: view.rate,
        };
        match state.key_hold.update(&sample) {
            KeyHoldAction::None => {}
            KeyHoldAction::Next => {
                shortcut_used = true;
                actions.push(Action::Next);
            }
            KeyHoldAction::Start => actions.push(Action::Rate(HOLD_RATE)),
            KeyHoldAction::Stop { restore_rate } => actions.push(Action::Rate(restore_rate)),
        }
        if let Some(remaining) = state.key_hold.pending_remaining(now) {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(remaining.max(0.0)));
        }
    } else if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight))
    {
        shortcut_used = true;
        actions.push(Action::Next);
    }
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
        shortcut_used = true;
        actions.push(Action::Volume(volume_step(view.volume, 0.05)));
    }
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
        shortcut_used = true;
        actions.push(Action::Volume(volume_step(view.volume, -0.05)));
    }
    if shortcut_used {
        state.touch();
    }

    // 顶部信息卡展开 / 收起动画：按帧间隔推进；动画未结束就持续要帧，默认折叠不额外耗帧。
    let header_animating = state.advance_header_expand(ui.input(|input| input.stable_dt));
    if header_animating {
        ui.ctx().request_repaint();
    }

    egui::Area::new(egui::Id::unique("tdeeeg-media-viewer"))
        .fixed_pos(screen.min)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            ui.set_clip_rect(screen);
            ui.set_min_size(screen.size());
            // 顶部信息卡（关闭钮 + 消息内容 + 元信息）两种样式共用；先量几何，
            // 滚轮缩放要知道指针是不是落在展开后需要滚动的卡片上。
            let header = state
                .ui_visible
                .then(|| ViewerHeader::layout(ui, chrome, view, state.header_progress()));
            // 长按加速的倍率胶囊贴在顶部信息卡下方；隐藏控制层时用同一高度，避免跳位。
            let hold_badge_top = header
                .as_ref()
                .map_or(chrome.top() + 60.0, |header| header.card.bottom() + 10.0);
            let (_, background) = ui.allocate_exact_size(screen.size(), Sense::click());
            if background.clicked() {
                // 点击空白不关闭播放器：面板可见时收起、隐藏时唤回（只切显隐，不碰播放状态）。
                // 若面板里正展开着菜单 / 信息卡正文，这一下先收它们、面板保留，
                // 免得点掉弹层的同一次点击把整块控制条也一起藏掉。
                state.click_ui_toggle(ui_was_visible);
            }
            ui.painter()
                .rect_filled(screen, CornerRadius::ZERO, backdrop_fill());

            let stage = screen;
            // 画面尺寸：CPU 路径看纹理分辨率；Android 直出没有纹理，用视频源尺寸。
            let stage_size = if view.gpu || view.hdr_wgpu {
                view.video_size
                    .map(|(width, height)| [width.max(1) as usize, height.max(1) as usize])
            } else {
                view.frame.as_ref().map(|texture| texture.resolution())
            };
            if let Some(size) = stage_size {
                let fitted = fit_inside(stage, (size[0] as i32, size[1] as i32));
                // 沉浸样式的放大 / 缩小：以画面中心为锚点缩放，超出部分由 clip 裁掉。
                let rect = if view.video && state.zoom > 1.0 + f32::EPSILON {
                    Rect::from_center_size(fitted.center(), fitted.size() * state.zoom)
                } else {
                    fitted
                };
                if view.hdr_wgpu {
                    // 桌面 HDR：画面在独立 wgpu 窗口里原生呈现；这里只同步位置 / 显隐，
                    // 并把当前可见的控制层矩形挖洞，让主窗口 glow 绘制的控件露出来。
                    {
                        let mut occluders: Vec<Rect> = Vec::new();
                        if state.ui_visible {
                            if let Some(header) = header.as_ref() {
                                occluders.push(header.card.expand(8.0));
                            }
                            let controls = match view.style {
                                crate::settings::appearance::VideoPlayerStyle::Classic => {
                                    let width =
                                        (screen.width() * 0.92).min(400.0).max(240.0);
                                    Rect::from_min_size(
                                        egui::pos2(
                                            screen.center().x - width * 0.5,
                                            chrome.bottom() - 16.0 - 80.0,
                                        ),
                                        Vec2::new(width, 80.0),
                                    )
                                    .expand(8.0)
                                }
                                _ => Rect::from_min_max(
                                    egui::pos2(
                                        chrome.left() + 16.0 - 8.0,
                                        chrome.bottom() - 16.0 - 56.0 - 8.0,
                                    ),
                                    egui::pos2(chrome.right() - 16.0 + 8.0, chrome.bottom() + 8.0),
                                ),
                            };
                            occluders.push(controls);
                            if view.total > 1 {
                                occluders.push(Rect::from_center_size(
                                    egui::pos2(chrome.left() + 28.0, chrome.center().y),
                                    Vec2::splat(52.0),
                                ));
                                occluders.push(Rect::from_center_size(
                                    egui::pos2(chrome.right() - 28.0, chrome.center().y),
                                    Vec2::splat(52.0),
                                ));
                            }
                        }
                        let waiting = !view.hdr_frame_ready
                            || view.loading
                            || view.buffering < 100;
                        if waiting {
                            occluders.push(Rect::from_center_size(
                                screen.center() + Vec2::new(0.0, 5.0),
                                Vec2::new(200.0, 120.0),
                            ));
                        }
                        if view.subtitle_image.is_none()
                            && !view.subtitle_is_ass
                            && view
                                .subtitle_text
                                .as_deref()
                                .is_some_and(|text| !text.trim().is_empty())
                        {
                            occluders.push(Rect::from_min_max(
                                egui::pos2(chrome.left(), chrome.bottom() - 200.0),
                                egui::pos2(chrome.right(), chrome.bottom() - 30.0),
                            ));
                        }
                        crate::tdlib::media::hdr_wgpu::set_layout(
                            rect,
                            &occluders,
                            ui.ctx().pixels_per_point(),
                            true,
                        );
                    }
                } else if view.gpu && view.gpu_frame_ready {
                    draw_gpu_video(ui, rect);
                } else if let Some(texture) = &view.frame {
                    ui.painter().image(
                        texture.id(),
                        rect,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                // ASS 原样渲染的叠加层：与视频同一矩形（已经含 zoom/letterbox 的 rect），
                // 预乘 RGBA 纹理直接叠上去；它为空时下面的纯文本降级才生效。
                if let Some(overlay) = &view.subtitle_image {
                    ui.painter().image(
                        overlay.id(),
                        rect,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                let response =
                    ui.interact(rect, egui::Id::unique("media-viewer-media"), Sense::click());
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                // 触控视频长按加速：只认真实触摸、起点落在画面内且没被上层可点击控件接管。
                // 达 0.5s 发一次 2x；松手 / 移出容忍距离 / 第二根手指落下时恢复按下前倍速。
                let mut hold_now = None;
                if view.video {
                    let (now, down, multi, start_time, origin, position) = ui.input(|input| {
                        (
                            input.time,
                            input.any_touches() && input.pointer.any_down(),
                            input.multi_touch().is_some(),
                            input.pointer.press_start_time(),
                            input.pointer.press_origin(),
                            input
                                .pointer
                                .interact_pos()
                                .or_else(|| input.pointer.latest_pos()),
                        )
                    });
                    let allow_start = !state.key_hold.is_busy();
                    let on_stage = view.error.is_none()
                        && origin.is_some_and(|origin| {
                            rect.contains(origin)
                                && !crate::ui::components::touch::click_widget_owns_press(
                                    ui.ctx(),
                                    origin,
                                    Some(response.id),
                                )
                        });
                    let double_click_delay = ui
                        .ctx()
                        .options(|options| options.input_options.max_double_click_delay);
                    let sample = HoldSample {
                        now,
                        down,
                        multi,
                        start_time,
                        origin,
                        position,
                        on_stage,
                        rate: view.rate,
                        allow_start,
                        double_click_delay,
                    };
                    hold_now = Some(now);
                    match state.hold.update(&sample) {
                        HoldAction::None => {}
                        HoldAction::Start => actions.push(Action::Rate(HOLD_RATE)),
                        HoldAction::Stop { restore_rate } => {
                            actions.push(Action::Rate(restore_rate))
                        }
                    }
                    if let Some(remaining) = state.hold.pending_remaining(now) {
                        ui.ctx()
                            .request_repaint_after(Duration::from_secs_f64(remaining.max(0.0)));
                    }
                }
                let hold_now = hold_now.unwrap_or_else(|| ui.input(|input| input.time));
                let suppress_hold_click = view.video && state.hold.suppresses_click();
                let suppress_hold_double =
                    view.video && state.hold.suppresses_double_click(hold_now);
                if response.clicked() && !suppress_hold_click {
                    if view.video && view.android {
                        // Android：点视频画面和点空白是同一套显隐切换（隐藏时状态栏一起隐藏），
                        // 不再切播放 / 暂停；按帧开始时的可见性决定这一下是收起还是唤回。
                        state.click_ui_toggle(ui_was_visible);
                    } else {
                        state.touch();
                        if view.video {
                            actions.push(Action::Toggle);
                        }
                    }
                }
                // 桌面保留双击切全屏；Android 双击也只走画面点击的显隐切换，避免冲突。
                if response.double_clicked() && !view.android && !suppress_hold_double {
                    state.touch();
                    state.fullscreen = !state.fullscreen;
                    actions.push(Action::Fullscreen(state.fullscreen));
                }
                // 沉浸样式没有缩放按钮：滚轮在画面上放大 / 缩小（1.0–3.0 倍）。
                if view.video
                    && view.style == crate::settings::appearance::VideoPlayerStyle::Immersive
                {
                    let over_video =
                        ui.input(|input| input.pointer.hover_pos())
                            .is_some_and(|pos| {
                                rect.contains(pos)
                                    && !header
                                        .as_ref()
                                        .is_some_and(|header| header.captures_wheel(pos))
                            });
                    if over_video {
                        // 真实滚轮到 events；调试桥（egui-mcp）只填 smooth_scroll_delta，
                        // 两个都读，取非零的那个。
                        let (wheel_events, smooth) = ui.input(|input| {
                            let events = input
                                .events
                                .iter()
                                .filter_map(|event| match event {
                                    egui::Event::MouseWheel { delta, .. } => Some(delta.y),
                                    _ => None,
                                })
                                .sum::<f32>();
                            (events, input.smooth_scroll_delta.y)
                        });
                        let scroll = if wheel_events.abs() > 0.01 {
                            wheel_events
                        } else {
                            smooth
                        };
                        if std::env::var_os("TD_TRACE").is_some() && scroll.abs() > 0.01 {
                            eprintln!(
                                "[media] wheel events={wheel_events} smooth={smooth} zoom={}",
                                state.zoom
                            );
                        }
                        if scroll.abs() > 0.5 {
                            state.zoom = zoom_after_scroll(state.zoom, scroll);
                            state.touch();
                        }
                    }
                }
            } else if view.video {
                ui.painter()
                    .rect_filled(screen, CornerRadius::ZERO, backdrop_fill());
            } else {
                let center = stage.center();
                ui.painter().circle_filled(
                    center,
                    54.0,
                    theme::blend(theme::card_bg(), theme::brand(), 0.18),
                );
                icons::paint(
                    ui,
                    icons::Icon::Music,
                    Rect::from_center_size(center, Vec2::splat(42.0)),
                    theme::brand(),
                );
            }

            if let Some(error) = &view.error {
                let center = stage.center();
                ui.painter().text(
                    center + Vec2::new(0.0, -18.0),
                    Align2::CENTER_CENTER,
                    error,
                    FontId::proportional(14.0),
                    theme::text_primary(),
                );
                let retry =
                    Rect::from_center_size(center + Vec2::new(0.0, 18.0), Vec2::new(92.0, 34.0));
                if stage_button(ui, retry, "Retry").clicked() {
                    state.touch();
                    actions.push(Action::Retry);
                }
            } else if view.video
                && ((!view.gpu && !view.hdr_wgpu && view.frame.is_none())
                    || (view.gpu && !view.gpu_frame_ready)
                    || (view.hdr_wgpu && !view.hdr_frame_ready)
                    || view.loading
                    || view.buffering < 100)
            {
                // 首帧未到、seek 到未缓存位置、或播放中卡住都显示加载指示器：
                // TDLib Range 流在 playbin 里通常不发 BUFFERING 消息，buffering
                // 会一直是 100，只靠它会导致黑屏/定格却没有任何提示。
                let center = stage.center();
                // 有画面时加载指示器叠在视频上，垫一层暗底保证对比度。
                if view.frame.is_some()
                    || (view.gpu && view.gpu_frame_ready)
                    || (view.hdr_wgpu && view.hdr_frame_ready)
                {
                    ui.painter().rect_filled(
                        Rect::from_center_size(
                            center + Vec2::new(0.0, 5.0),
                            Vec2::new(168.0, 96.0),
                        ),
                        CornerRadius::same(16),
                        Color32::from_black_alpha(130),
                    );
                }
                widgets::spinner_styled_at(
                    ui,
                    Rect::from_center_size(center - Vec2::new(0.0, 16.0), Vec2::splat(40.0)),
                    view.loading_style,
                );
                let percent = if view.buffering < 100 {
                    Some(view.buffering)
                } else {
                    view.load_percent
                };
                let label =
                    match percent {
                        Some(percent) if percent < 100 => crate::i18n::tr_owned("own.overlays.buffering")
                            .replacen("{}", &percent.clamp(0, 100).to_string(), 1),
                        // seek/卡顿的等待：下载百分比可能已经 100%（整体下完但目标
                        // 位置还没就绪），不要写成「正在解码」误导用户。
                        _ if view.loading => crate::i18n::tr_owned("own.overlays.buffering_2").to_owned(),
                        // 文件已下载完但首帧还没解出来：不要继续显示 100%，
                        // 否则看起来像「卡在 100%」。
                        Some(_) => crate::i18n::tr_owned("own.overlays.decoding").to_owned(),
                        None => crate::i18n::tr("Loading", "Loading").to_owned(),
                    };
                ui.painter().text(
                    center + Vec2::new(0.0, 26.0),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(13.0),
                    theme::text_muted(),
                );
            }

            // 纯文本字幕降级：只有没有 ASS 叠加层时才画（ASS 轨的原样样式由上面的
            // subtitle_image 覆盖；SRT 等没有 ASS 头的轨仍走这里）。
            if view.subtitle_image.is_none() && !view.subtitle_is_ass {
                if let Some(subtitle) = view
                    .subtitle_text
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                let lines: Vec<&str> = subtitle
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .collect();
                let line_height = 26.0;
                let bottom = chrome.bottom() - 96.0;
                let font = FontId::proportional(20.0);
                for (index, line) in lines.iter().enumerate() {
                    let y = bottom - line_height * (lines.len() - 1 - index) as f32;
                    let center = egui::pos2(stage.center().x, y);
                    // 画面明暗不定：先描一圈暗边再画白字，任何底色都看得清。
                    for offset in [
                        Vec2::new(-1.5, 0.0),
                        Vec2::new(1.5, 0.0),
                        Vec2::new(0.0, -1.5),
                        Vec2::new(0.0, 1.5),
                    ] {
                        ui.painter().text(
                            center + offset,
                            Align2::CENTER_CENTER,
                            *line,
                            font.clone(),
                            Color32::from_black_alpha(210),
                        );
                    }
                    ui.painter().text(
                        center,
                        Align2::CENTER_CENTER,
                        *line,
                        font.clone(),
                        Color32::WHITE,
                    );
                }
                }
            }

            if view.video && (state.hold.is_active() || state.key_hold.is_active()) {
                draw_hold_badge(ui, chrome, hold_badge_top);
            }

            if state.ui_visible {
                // 关闭按钮属于控制层，现在并入顶部信息卡一起显隐：隐藏状态点卡片那块空白
                // 只唤出控制条，不会误关播放器。
                let header_bottom = header
                    .as_ref()
                    .map_or(chrome.top() + 56.0, |header| header.card.bottom());
                if let Some(header) = header {
                    header.show(ui, state, &mut actions);
                }
                if view.total > 1 {
                    let previous = Rect::from_center_size(
                        egui::pos2(chrome.left() + 28.0, chrome.center().y),
                        Vec2::splat(40.0),
                    );
                    let next = Rect::from_center_size(
                        egui::pos2(chrome.right() - 28.0, chrome.center().y),
                        Vec2::splat(40.0),
                    );
                    if circle_button_sized(
                        ui,
                        previous,
                        icons::Icon::ChevronLeft,
                        Color32::from_black_alpha(80),
                        24.0,
                    )
                    .clicked()
                    {
                        state.touch();
                        actions.push(Action::Previous);
                    }
                    if circle_button_sized(
                        ui,
                        next,
                        icons::Icon::ChevronRight,
                        Color32::from_black_alpha(80),
                        24.0,
                    )
                    .clicked()
                    {
                        state.touch();
                        actions.push(Action::Next);
                    }
                    // 沉浸样式左上角是信息卡，不再重复画序号；经典样式把序号放在卡片下方。
                    if view.style != crate::settings::appearance::VideoPlayerStyle::Immersive {
                        ui.painter().text(
                            egui::pos2(chrome.left() + 16.0, header_bottom + 10.0),
                            Align2::LEFT_CENTER,
                            &format!("{} / {}", view.index + 1, view.total),
                            FontId::proportional(12.0),
                            theme::text_faint(),
                        );
                    }
                }
                if view.style == crate::settings::appearance::VideoPlayerStyle::Immersive {
                    draw_immersive_controls(ui, chrome, view, state, &mut actions);
                } else {
                    draw_controls(ui, chrome, view, state, &mut actions);
                }
            }
        });

    ui.ctx().request_repaint_after(Duration::from_millis(100));
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, Event, Modifiers, PointerButton, RawInput, TouchId};

    fn screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 800.0))
    }

    fn view() -> View {
        View {
            caption: String::new(),
            video: true,
            android: false,
            playing: true,
            position_ms: 0,
            duration_ms: 60_000,
            buffering: 100,
            error: None,
            video_size: Some((400, 800)),
            volume: 1.0,
            rate: 1.25,
            frame: None,
            gpu: true,
            gpu_frame_ready: true,
            hdr_wgpu: false,
            hdr_frame_ready: false,
            qualities: Vec::new(),
            quality_id: 0,
            load_percent: Some(100),
            buffered: Vec::new(),
            loading: false,
            index: 0,
            total: 1,
            loading_style: crate::settings::LoadingStyle::default(),
            style: crate::settings::appearance::VideoPlayerStyle::Classic,
            audio_tracks: 0,
            subtitle_tracks: 0,
            audio_labels: Vec::new(),
            subtitle_labels: Vec::new(),
            subtitle_text: None,
            subtitle_image: None,
            subtitle_is_ass: false,
            audio_index: 0,
            subtitle_index: -1,
            meta: String::new(),
        }
    }

    fn raw(time: f64, events: Vec<Event>) -> RawInput {
        RawInput {
            time: Some(time),
            screen_rect: Some(screen()),
            events,
            ..Default::default()
        }
    }

    fn frame(ctx: &Context, view: &View, state: &mut ViewerState, input: RawInput) -> Vec<Action> {
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            actions.extend(show(ui, view, state));
        });
        // 无头帧不上传纹理：清掉 delta，避免测试结束时 epaint 的未处理纹理断言触发。
        output.textures_delta.clear();
        actions
    }

    fn touch_start(pos: Pos2) -> Vec<Event> {
        vec![
            Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: TouchId(0),
                phase: TouchPhase::Start,
                pos,
                force: None,
            },
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    fn touch_end(pos: Pos2) -> Vec<Event> {
        vec![
            Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: TouchId(0),
                phase: TouchPhase::End,
                pos,
                force: None,
            },
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
            Event::PointerGone,
        ]
    }

    fn mouse_button(pos: Pos2, pressed: bool) -> Vec<Event> {
        let mut events = vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }];
        if pressed {
            events.insert(0, Event::PointerMoved(pos));
        } else {
            events.push(Event::PointerGone);
        }
        events
    }

    fn touch_move(pos: Pos2) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: TouchId(0),
                phase: TouchPhase::Move,
                pos,
                force: None,
            },
        ]
    }

    fn arrow_right(pressed: bool, repeat: bool) -> Vec<Event> {
        vec![Event::Key {
            key: egui::Key::ArrowRight,
            physical_key: Some(egui::Key::ArrowRight),
            pressed,
            repeat,
            modifiers: Modifiers::NONE,
        }]
    }

    fn warmup(ctx: &Context, view: &View, state: &mut ViewerState) {
        assert!(frame(ctx, view, state, raw(9.0, vec![])).is_empty());
        assert!(frame(ctx, view, state, raw(9.5, vec![])).is_empty());
    }

    #[test]
    fn touch_hold_emits_rate_and_suppresses_release_click_and_double_click() {
        let ctx = Context::default();
        let view = view();
        let mut state = ViewerState::default();
        warmup(&ctx, &view, &mut state);
        let pos = Pos2::new(200.0, 400.0);

        assert!(frame(&ctx, &view, &mut state, raw(10.0, touch_start(pos))).is_empty());
        assert!(frame(&ctx, &view, &mut state, raw(10.3, vec![])).is_empty());
        assert!(!state.hold.is_active());

        assert_eq!(
            frame(&ctx, &view, &mut state, raw(10.5, vec![])),
            vec![Action::Rate(HOLD_RATE)]
        );
        assert!(state.hold.is_active());
        assert!(frame(&ctx, &view, &mut state, raw(10.55, vec![])).is_empty());

        // 0.6s 松手原本落在 egui 的点击窗口内：只恢复倍速，不切播放 / 暂停。
        assert_eq!(
            frame(&ctx, &view, &mut state, raw(10.6, touch_end(pos))),
            vec![Action::Rate(1.25)]
        );
        assert!(!state.hold.is_active());

        // 紧随其后的轻点仍可切换播放，但不能因上一次被吞掉的点击被算成双击全屏。
        assert!(frame(&ctx, &view, &mut state, raw(10.7, touch_start(pos))).is_empty());
        let actions = frame(&ctx, &view, &mut state, raw(10.75, touch_end(pos)));
        assert!(actions.contains(&Action::Toggle), "{actions:?}");
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::Fullscreen(_))),
            "{actions:?}"
        );
    }

    #[test]
    fn touch_move_after_hold_started_keeps_rate_until_release() {
        let ctx = Context::default();
        let view = view();
        let mut state = ViewerState::default();
        warmup(&ctx, &view, &mut state);
        let start = Pos2::new(200.0, 400.0);

        assert!(frame(&ctx, &view, &mut state, raw(110.0, touch_start(start))).is_empty());
        assert_eq!(
            frame(&ctx, &view, &mut state, raw(110.5, vec![])),
            vec![Action::Rate(HOLD_RATE)]
        );
        assert!(state.hold.is_active());

        // 已经加速后移动超过 8pt：不恢复倍速，继续 2x。
        let moved = Pos2::new(330.0, 480.0);
        assert!(frame(&ctx, &view, &mut state, raw(110.6, touch_move(moved))).is_empty());
        assert!(state.hold.is_active());
        assert!(frame(&ctx, &view, &mut state, raw(110.7, vec![])).is_empty());
        assert!(state.hold.is_active());

        // 抬手才恢复，且不触发播放 / 暂停或全屏。
        assert_eq!(
            frame(&ctx, &view, &mut state, raw(110.8, touch_end(moved))),
            vec![Action::Rate(1.25)]
        );
        assert!(!state.hold.is_active());
    }

    #[test]
    fn short_touch_tap_still_toggles_playback() {
        let ctx = Context::default();
        let view = view();
        let mut state = ViewerState::default();
        warmup(&ctx, &view, &mut state);
        let pos = Pos2::new(200.0, 400.0);

        assert!(frame(&ctx, &view, &mut state, raw(20.0, touch_start(pos))).is_empty());
        assert_eq!(
            frame(&ctx, &view, &mut state, raw(20.2, touch_end(pos))),
            vec![Action::Toggle]
        );
        assert!(!state.hold.is_active());
    }

    #[test]
    fn mouse_hold_never_sends_rate() {
        let ctx = Context::default();
        let view = view();
        let mut state = ViewerState::default();
        warmup(&ctx, &view, &mut state);
        let pos = Pos2::new(200.0, 400.0);

        assert!(frame(&ctx, &view, &mut state, raw(30.0, mouse_button(pos, true))).is_empty());
        assert!(frame(&ctx, &view, &mut state, raw(30.3, vec![])).is_empty());
        assert!(frame(&ctx, &view, &mut state, raw(30.6, vec![])).is_empty());
        assert!(!state.hold.is_active());
        assert_eq!(
            frame(
                &ctx,
                &view,
                &mut state,
                raw(30.65, mouse_button(pos, false))
            ),
            vec![Action::Toggle]
        );
    }

    #[test]
    fn right_arrow_hold_emits_rate_and_restores_without_next() {
        let ctx = Context::default();
        let view = view();
        let mut state = ViewerState::default();
        warmup(&ctx, &view, &mut state);

        assert!(frame(&ctx, &view, &mut state, raw(70.0, arrow_right(true, false))).is_empty());
        assert!(frame(&ctx, &view, &mut state, raw(70.2, arrow_right(true, true))).is_empty());
        assert!(frame(&ctx, &view, &mut state, raw(70.3, vec![])).is_empty());
        assert!(!state.key_hold.is_active());

        assert_eq!(
            frame(&ctx, &view, &mut state, raw(70.5, vec![])),
            vec![Action::Rate(HOLD_RATE)]
        );
        assert!(state.key_hold.is_active());
        assert!(frame(&ctx, &view, &mut state, raw(70.6, vec![])).is_empty());

        assert_eq!(
            frame(
                &ctx,
                &view,
                &mut state,
                raw(70.7, arrow_right(false, false))
            ),
            vec![Action::Rate(1.25)]
        );
        assert!(!state.key_hold.is_active());
    }

    #[test]
    fn right_arrow_tap_triggers_next_once_on_release() {
        let ctx = Context::default();
        let view = view();
        let mut state = ViewerState::default();
        warmup(&ctx, &view, &mut state);

        assert!(frame(&ctx, &view, &mut state, raw(80.0, arrow_right(true, false))).is_empty());
        assert_eq!(
            frame(
                &ctx,
                &view,
                &mut state,
                raw(80.05, arrow_right(false, false))
            ),
            vec![Action::Next]
        );
        assert!(!state.key_hold.is_busy());
    }

    #[test]
    fn touch_hold_blocks_right_arrow_acceleration_and_next() {
        let ctx = Context::default();
        let view = view();
        let mut state = ViewerState::default();
        warmup(&ctx, &view, &mut state);
        let pos = Pos2::new(200.0, 400.0);

        assert!(frame(&ctx, &view, &mut state, raw(90.0, touch_start(pos))).is_empty());
        assert!(frame(&ctx, &view, &mut state, raw(90.2, arrow_right(true, false))).is_empty());
        assert!(frame(&ctx, &view, &mut state, raw(90.3, vec![])).is_empty());
        assert_eq!(
            frame(&ctx, &view, &mut state, raw(90.5, vec![])),
            vec![Action::Rate(HOLD_RATE)]
        );
        assert!(state.hold.is_active());
        assert!(!state.key_hold.is_busy());
        assert!(frame(
            &ctx,
            &view,
            &mut state,
            raw(90.55, arrow_right(false, false))
        )
        .is_empty());
        assert_eq!(
            frame(&ctx, &view, &mut state, raw(90.6, touch_end(pos))),
            vec![Action::Rate(1.25)]
        );
    }

    #[test]
    fn right_arrow_hold_blocks_touch_acceleration_and_click() {
        let ctx = Context::default();
        let view = view();
        let mut state = ViewerState::default();
        warmup(&ctx, &view, &mut state);
        let pos = Pos2::new(200.0, 400.0);

        assert!(frame(
            &ctx,
            &view,
            &mut state,
            raw(100.0, arrow_right(true, false))
        )
        .is_empty());
        assert_eq!(
            frame(&ctx, &view, &mut state, raw(100.5, vec![])),
            vec![Action::Rate(HOLD_RATE)]
        );
        assert!(state.key_hold.is_active());
        assert!(frame(&ctx, &view, &mut state, raw(100.55, touch_start(pos))).is_empty());
        assert!(frame(&ctx, &view, &mut state, raw(100.8, vec![])).is_empty());
        assert!(frame(&ctx, &view, &mut state, raw(101.05, vec![])).is_empty());
        assert!(!state.hold.is_active());
        assert!(state.key_hold.is_active());
        assert!(frame(&ctx, &view, &mut state, raw(101.1, touch_end(pos))).is_empty());
        assert_eq!(
            frame(
                &ctx,
                &view,
                &mut state,
                raw(101.15, arrow_right(false, false))
            ),
            vec![Action::Rate(1.25)]
        );
    }

    #[test]
    fn touch_hold_on_header_close_button_does_not_accelerate() {
        let ctx = Context::default();
        let view = view();
        let mut state = ViewerState::default();
        state.ui_visible = true;
        warmup(&ctx, &view, &mut state);
        let close_pos = Pos2::new(34.0, 28.0);

        assert!(frame(&ctx, &view, &mut state, raw(40.0, touch_start(close_pos))).is_empty());
        assert!(frame(&ctx, &view, &mut state, raw(40.3, vec![])).is_empty());
        assert!(frame(&ctx, &view, &mut state, raw(40.6, vec![])).is_empty());
        assert!(!state.hold.is_active());
        assert_eq!(
            frame(&ctx, &view, &mut state, raw(40.65, touch_end(close_pos))),
            vec![Action::Close]
        );
    }
}

/// 触控 / 右方向键长按加速提示：顶部居中的倍率胶囊（「2x」语言无关，不新增说明文案）。
fn draw_hold_badge(ui: &Ui, chrome: Rect, top: f32) {
    let text = format!("{}x", format_rate(HOLD_RATE));
    let galley = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(13.0), Color32::WHITE);
    let size = Vec2::new((galley.size().x + 30.0).max(56.0), 30.0);
    let rect = Rect::from_min_size(egui::pos2(chrome.center().x - size.x * 0.5, top), size);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(15), Color32::from_black_alpha(178));
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(15),
        Stroke::new(1.0, Color32::from_white_alpha(30)),
        StrokeKind::Inside,
    );
    let text_pos = rect.center() - galley.size() * 0.5;
    ui.painter().galley(text_pos, galley, Color32::WHITE);
}

/// 顶部信息卡（经典 / 沉浸两种样式共用）。
///
/// 一张半透明圆角卡：最左是关闭按钮，中间是消息内容（主标题）+ 发送时间 · 大小 · 分辨率，
/// 消息内容默认折叠一行（超出用「…」截断）并在右侧给展开按钮；展开后卡片加宽到上限、
/// 正文多行换行，超过高度上限在卡内纵向滚动。展开 / 收起按 `progress`（缓动后 0..1）
/// 平滑插值卡片宽高、正文视口高度与箭头旋转。
pub(super) struct ViewerHeader<'a> {
    pub(super) card: Rect,
    pub(super) close: Rect,
    pub(super) arrow: Option<Rect>,
    /// 折叠态单行标题（消息内容）。
    pub(super) title: Option<Arc<egui::Galley>>,
    /// 单行副标题（时间 · 大小 · 分辨率）。
    pub(super) meta: Option<Arc<egui::Galley>>,
    meta_pos: Option<egui::Pos2>,
    text_left: f32,
    title_top: f32,
    pub(super) text_width: f32,
    pub(super) title_viewport_h: f32,
    caption: &'a str,
    /// 缓动后的展开进度：0 = 折叠，1 = 完全展开。
    pub(super) progress: f32,
    pub(super) expandable: bool,
    /// 展开后的正文是否超过高度上限、需要卡内滚动。
    pub(super) scrollable: bool,
}

impl<'a> ViewerHeader<'a> {
    /// 量出顶部信息卡几何。`progress` 是已缓动的展开进度（见 `ViewerState::header_progress`）。
    pub(super) fn layout(ui: &Ui, screen: Rect, view: &'a View, progress: f32) -> Self {
        let progress = progress.clamp(0.0, 1.0);
        let caption = view.caption.as_str();
        let meta_text = view.meta.as_str();
        let has_caption = !caption.trim().is_empty();
        let has_meta = !meta_text.trim().is_empty();

        let available_card_w = (screen.width() - HEADER_MARGIN_X * 2.0).max(120.0);
        let left_block = HEADER_PAD_LEFT + HEADER_CLOSE + HEADER_CLOSE_GAP;
        let arrow_block = HEADER_ARROW_GAP + HEADER_ARROW;
        // 先按「有展开按钮」的宽度量单行标题，判断内容是不是真的装不下；装得下就不显示箭头。
        let probe_limit = HEADER_COLLAPSED_TEXT_MAX_W
            .min((available_card_w - left_block - HEADER_PAD_RIGHT - arrow_block).max(40.0));
        let natural_title_w = if has_caption {
            ui.painter()
                .layout_no_wrap(
                    caption.to_string(),
                    FontId::proportional(HEADER_TITLE_SIZE),
                    Color32::WHITE,
                )
                .size()
                .x
        } else {
            0.0
        };
        let expandable =
            has_caption && (caption.contains('\n') || natural_title_w > probe_limit + 0.5);
        let arrow_w = if expandable { arrow_block } else { 0.0 };
        let collapsed_text_limit = HEADER_COLLAPSED_TEXT_MAX_W
            .min((available_card_w - left_block - HEADER_PAD_RIGHT - arrow_w).max(40.0));

        let title =
            has_caption.then(|| header_text(ui, caption, HEADER_TITLE_SIZE, collapsed_text_limit));
        let meta =
            has_meta.then(|| header_text(ui, meta_text, HEADER_META_SIZE, collapsed_text_limit));
        let title_line_h = title.as_ref().map_or(0.0, |galley| galley.size().y);
        let meta_h = meta.as_ref().map_or(0.0, |galley| galley.size().y);
        let collapsed_text_w = title
            .as_ref()
            .map_or(0.0, |galley| galley.size().x)
            .max(meta.as_ref().map_or(0.0, |galley| galley.size().x));

        let collapsed_card_w =
            (left_block + collapsed_text_w + arrow_w + HEADER_PAD_RIGHT).min(available_card_w);
        let expanded_card_w = if expandable {
            available_card_w.min(HEADER_EXPANDED_MAX_W)
        } else {
            collapsed_card_w
        };
        let expanded_text_w = (expanded_card_w - left_block - arrow_w - HEADER_PAD_RIGHT).max(40.0);
        let full_title_h = if expandable {
            header_wrapped(ui, caption, HEADER_TITLE_SIZE, expanded_text_w)
                .size()
                .y
                .max(title_line_h)
        } else {
            title_line_h
        };
        let expanded_viewport_h = if expandable {
            full_title_h.min(HEADER_EXPANDED_MAX_H)
        } else {
            title_line_h
        };
        let scrollable = expandable && full_title_h > HEADER_EXPANDED_MAX_H + 0.5;

        let content_collapsed_h = title_line_h + meta_h;
        let collapsed_h = (content_collapsed_h + HEADER_VERTICAL_PAD * 2.0).max(HEADER_MIN_H);
        let vertical_pad = (collapsed_h - content_collapsed_h) * 0.5;
        let card_w = if expandable {
            collapsed_card_w + (expanded_card_w - collapsed_card_w) * progress
        } else {
            collapsed_card_w
        };
        let title_viewport_h = if has_caption {
            title_line_h + (expanded_viewport_h - title_line_h) * progress
        } else {
            0.0
        };
        let card_h = vertical_pad * 2.0 + title_viewport_h + meta_h;
        let card = Rect::from_min_size(
            screen.min + Vec2::new(HEADER_MARGIN_X, HEADER_MARGIN_TOP),
            Vec2::new(card_w, card_h),
        );
        let close = Rect::from_min_size(
            egui::pos2(
                card.left() + HEADER_PAD_LEFT,
                card.top() + (collapsed_h - HEADER_CLOSE) * 0.5,
            ),
            Vec2::splat(HEADER_CLOSE),
        );
        let text_left = card.left() + left_block;
        let text_width = (card_w - left_block - arrow_w - HEADER_PAD_RIGHT).max(40.0);
        let title_top = card.top() + vertical_pad;
        let meta_pos = meta
            .as_ref()
            .map(|_| egui::pos2(text_left, title_top + title_viewport_h));
        let arrow = expandable.then(|| {
            Rect::from_center_size(
                egui::pos2(
                    text_left + text_width + HEADER_ARROW_GAP + HEADER_ARROW * 0.5,
                    title_top + title_line_h * 0.5,
                ),
                Vec2::splat(HEADER_ARROW),
            )
        });

        Self {
            card,
            close,
            arrow,
            title,
            meta,
            meta_pos,
            text_left,
            title_top,
            text_width,
            title_viewport_h,
            caption,
            progress,
            expandable,
            scrollable,
        }
    }

    /// 展开后信息卡是否要吃掉滚轮（正文滚动优先于沉浸样式的滚轮缩放）。
    pub(super) fn captures_wheel(&self, pos: egui::Pos2) -> bool {
        self.expandable && self.progress > 0.0 && self.card.contains(pos)
    }

    /// 画卡片并处理关闭 / 展开按钮点击。
    pub(super) fn show(self, ui: &mut Ui, state: &mut ViewerState, actions: &mut Vec<Action>) {
        ui.painter().rect_filled(
            self.card,
            CornerRadius::same(HEADER_RADIUS),
            Color32::from_black_alpha(165),
        );
        ui.painter().rect_stroke(
            self.card,
            CornerRadius::same(HEADER_RADIUS),
            Stroke::new(1.0, Color32::from_white_alpha(24)),
            StrokeKind::Inside,
        );

        // 关闭按钮：卡片内部左侧，悬停给同圆角底色（V6）。
        let close = ui.interact(
            self.close,
            egui::Id::unique("media-viewer-header-close"),
            Sense::click(),
        );
        if close.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            ui.painter().rect_filled(
                self.close,
                CornerRadius::same(8),
                Color32::from_white_alpha(18),
            );
        }
        icons::paint(
            ui,
            icons::Icon::Close,
            Rect::from_center_size(self.close.center(), Vec2::splat(16.0)),
            Color32::from_white_alpha(225),
        );
        if close.clicked() {
            state.touch();
            actions.push(Action::Close);
        }

        if self.progress <= 0.0 || !self.expandable {
            if let Some(title) = &self.title {
                ui.painter().galley(
                    egui::pos2(self.text_left, self.title_top),
                    title.clone(),
                    Color32::WHITE,
                );
            }
        } else {
            // 展开 / 收起动画中：正文按当前卡片宽度换行，裁到插值后的视口高度；
            // 高度封顶后由卡内 ScrollArea 纵向滚动，卡片高度不再增长。
            let viewport = Rect::from_min_size(
                egui::pos2(self.text_left, self.title_top),
                Vec2::new(self.text_width, self.title_viewport_h),
            );
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(viewport));
            let scroll_salt = ui.scope_id().with("media-viewer-header-caption");
            crate::ui::components::touch_scroll::prepare(&child, scroll_salt);
            crate::ui::components::touch_scroll::vertical(scroll_salt)
                .scroll_bar_visibility(if self.scrollable {
                    egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
                } else {
                    egui::scroll_area::ScrollBarVisibility::AlwaysHidden
                })
                .max_height(self.title_viewport_h)
                .auto_shrink([false, false])
                .show(&mut child, |ui| {
                    ui.set_width(self.text_width);
                    // 直接用与量高相同的 LayoutJob 画：长 URL / 无空格串也按最大宽度断行，
                    // 不会撑破卡片横向边界。
                    let galley = ui.painter().layout_job(header_wrap_job(
                        self.caption,
                        HEADER_TITLE_SIZE,
                        self.text_width,
                    ));
                    let (rect, _) = ui.allocate_exact_size(
                        Vec2::new(self.text_width, galley.size().y),
                        Sense::hover(),
                    );
                    ui.painter().galley(rect.min, galley, Color32::WHITE);
                });
        }
        if let (Some(meta), Some(pos)) = (&self.meta, self.meta_pos) {
            ui.painter()
                .galley(pos, meta.clone(), Color32::from_white_alpha(170));
        }
        if let Some(arrow) = self.arrow {
            let response = ui.interact(
                arrow,
                egui::Id::unique("media-viewer-header-expand"),
                Sense::click(),
            );
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                ui.painter().rect_filled(
                    arrow,
                    CornerRadius::same(8),
                    Color32::from_white_alpha(18),
                );
            }
            icons::paint_rotated(
                ui,
                icons::Icon::ChevronDown,
                Rect::from_center_size(arrow.center(), Vec2::splat(16.0)),
                Color32::from_white_alpha(225),
                std::f32::consts::PI * self.progress,
            );
            if response.clicked() {
                state.touch();
                state.toggle_header_expanded();
                // 下一帧就开始推进动画（不等 100ms 的常驻重绘间隔）。
                ui.ctx().request_repaint();
            }
        }
    }
}

/// 单行、超宽用「…」截断的顶部信息卡文字。
fn header_text(ui: &Ui, text: &str, size: f32, max_width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(
        text.to_string(),
        FontId::proportional(size),
        Color32::WHITE,
        max_width,
    );
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    ui.painter().layout_job(job)
}

/// 展开态正文的可换行排版：按 `max_width` 换行，无空格长串也允许任意断行。
fn header_wrap_job(text: &str, size: f32, max_width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::simple(
        text.to_string(),
        FontId::proportional(size),
        Color32::WHITE,
        max_width,
    );
    job.wrap.max_width = max_width;
    job.wrap.break_anywhere = true;
    job
}

/// 展开态的可换行正文排版（只用来量目标高度）。
fn header_wrapped(ui: &Ui, text: &str, size: f32, max_width: f32) -> Arc<egui::Galley> {
    ui.painter()
        .layout_job(header_wrap_job(text, size, max_width))
}

/// 查看器底部说明卡片（图片 / 视频共用）。
///
/// 最大宽度铺满、左右 16 / 上下 8 内边距：
/// 卡片宽高跟着文字收口，只有一个短说明时就是一枚小胶囊，只有长说明才铺到上限并在卡内滚动。
///
/// 高度上限比 `4.2rem`（约两行半）放宽：查看器里的说明本来就该能读
/// 超过屏高 40%（上限 320pt）才滚动，滚动条隐藏。
pub(super) struct CaptionCard {
    pub(super) card: Rect,
    galley: Arc<egui::Galley>,
    /// 文字超出高度上限：卡片内滚动，正文交给 `ScrollArea` 画。
    pub(super) scrollable: bool,
    text: String,
}

impl CaptionCard {
    /// 量出卡片几何。`bottom` 是卡片底边，`width` 是可用宽度；
    /// `hug_width` 为真时再按文字宽度收口（图片查看器），
    /// 为假时保持整宽（视频查看器的说明卡在控制条下方， 是）。
    pub(super) fn layout(
        ui: &Ui,
        stage: Rect,
        caption: &str,
        bottom: f32,
        width: f32,
        hug_width: bool,
    ) -> Option<Self> {
        if caption.trim().is_empty() {
            return None;
        }
        let available = width.min((stage.width() - 32.0).max(96.0)).max(96.0);
        let text_width = (available - CAPTION_PAD.x * 2.0).max(32.0);
        let galley = ui.painter().layout_job(caption_job(caption, text_width));
        // 上限同时受屏幕高度和卡片底边约束：卡片不会顶出查看器。
        let max_height = (stage.height() * 0.4)
            .clamp(CAPTION_PAD.y * 2.0 + 48.0, 320.0)
            .min((bottom - 16.0).max(CAPTION_PAD.y * 2.0 + 24.0));
        let scrollable = galley.size().y + CAPTION_PAD.y * 2.0 > max_height;
        let card_width = if hug_width && !scrollable {
            (galley.size().x + CAPTION_PAD.x * 2.0).clamp(96.0, available)
        } else {
            available
        };
        let card_height = if scrollable {
            max_height
        } else {
            galley.size().y + CAPTION_PAD.y * 2.0
        };
        Some(Self {
            card: Rect::from_min_size(
                egui::pos2(stage.center().x - card_width * 0.5, bottom - card_height),
                Vec2::new(card_width, card_height),
            ),
            galley,
            scrollable,
            text: caption.to_owned(),
        })
    }

    /// 画卡片与说明文字（宽高已按内容收口，文字居中）。
    pub(super) fn paint(&self, ui: &mut Ui) {
        ui.painter().rect_filled(
            self.card,
            CornerRadius::same(16),
            Color32::from_black_alpha(160),
        );
        // 深色画面（视频帧 / 暗色图片）里纯黑卡片会整块消失，加一圈 1pt 浅描边，
        // 与视频查看器控制卡同一套语言。
        ui.painter().rect_stroke(
            self.card,
            CornerRadius::same(16),
            Stroke::new(1.0, Color32::from_white_alpha(28)),
            StrokeKind::Inside,
        );
        let color = Color32::from_white_alpha(225);
        if !self.scrollable {
            // `LayoutJob::halign = Center` 时 epaint 把每行摆在 x∈[-w/2, w/2]，
            // 也就是 `Painter::galley` 的 x 是**行中心**而不是左边缘（写左边缘会把
            // 文字整段推到卡片左边外面）。这里给卡片水平中心 + 上内边距。
            ui.painter().galley(
                egui::pos2(self.card.center().x, self.card.top() + CAPTION_PAD.y),
                self.galley.clone(),
                color,
            );
            return;
        }
        // 超长说明：卡内滚动，滚动条隐藏。
        let inner = self.card.shrink2(CAPTION_PAD);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        let scroll_salt = ui.scope_id().with("viewer-caption-scroll");
        crate::ui::components::touch_scroll::prepare(&child, scroll_salt);
        crate::ui::components::touch_scroll::vertical(scroll_salt)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .auto_shrink([false, false])
            .show(&mut child, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(self.text.as_str())
                            .size(CAPTION_TEXT_SIZE)
                            .color(color),
                    )
                    .wrap_mode(egui::TextWrapMode::Wrap)
                    // 超长说明也按 `text-center` 居中。
                    .halign(egui::Align::Center),
                );
            });
    }
}

/// 说明文字排版：14pt、按 `max_width` 换行、每行居中。
fn caption_job(caption: &str, max_width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.halign = egui::Align::Center;
    job.wrap = egui::text::TextWrapping {
        max_width,
        ..Default::default()
    };
    job.append(
        caption,
        0.0,
        egui::text::TextFormat {
            font_id: FontId::proportional(CAPTION_TEXT_SIZE),
            color: Color32::from_white_alpha(225),
            ..Default::default()
        },
    );
    job
}

const ALBUM_STRIP_H: f32 = 68.0;
const ALBUM_ENTER_SECONDS: f32 = 0.20;
const STEP_SLIDE_SECONDS: f32 = 0.28;
const FADE_SWITCH_SECONDS: f32 = 0.16;
const DOUBLE_TAP_ZOOM: f32 = 2.0;
const DOUBLE_TAP_SECONDS: f32 = 0.22;
const DISMISS_COMMIT_DISTANCE: f32 = 120.0;
const DISMISS_FLING_VELOCITY: f32 = 1_000.0;

fn album_strip_allowed(view: &ImageView<'_>, screen: Rect) -> bool {
    view.album.is_some()
        && !(cfg!(target_os = "android") && screen.width() > screen.height())
}

fn album_strip_band(screen: Rect, chrome: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(screen.left(), chrome.bottom() - ALBUM_STRIP_H),
        Pos2::new(screen.right(), chrome.bottom()),
    )
}

fn image_stage(view: &ImageView<'_>, screen: Rect, chrome: Rect) -> Rect {
    if album_strip_allowed(view, screen) && screen.height() > screen.width() {
        Rect::from_min_max(
            screen.min,
            Pos2::new(screen.right(), album_strip_band(screen, chrome).top()),
        )
    } else {
        screen
    }
}

fn image_nav_buttons(chrome: Rect) -> (Rect, Rect) {
    (
        Rect::from_center_size(
            Pos2::new(chrome.left() + 28.0, chrome.center().y),
            Vec2::splat(40.0),
        ),
        Rect::from_center_size(
            Pos2::new(chrome.right() - 28.0, chrome.center().y),
            Vec2::splat(40.0),
        ),
    )
}

fn step_target(view: &ImageView<'_>, direction: i8) -> Option<usize> {
    if view.total <= 1 {
        return None;
    }
    let target = if direction > 0 {
        (view.index + 1) % view.total
    } else {
        (view.index + view.total - 1) % view.total
    };
    (target != view.index).then_some(target)
}

fn prepare_step_switch(
    state: &mut ImageViewerState,
    view: &ImageView<'_>,
    direction: i8,
) -> bool {
    if state.dismiss_motion.is_some() || state.pending_switch.is_some() {
        return false;
    }
    let Some(target_index) = step_target(view, direction) else {
        return false;
    };
    state.pending_switch = Some(PendingImageSwitch {
        from_index: view.index,
        target_index,
        from_message_id: view.message_id,
        switch: ImageSwitch::Step {
            direction,
            duration: STEP_SLIDE_SECONDS,
        },
    });
    state.page_motion = None;
    state.touch = None;
    state.touch();
    true
}

fn album_position(album: &ImageAlbum<'_>, message_id: i64) -> Option<usize> {
    album
        .items
        .iter()
        .position(|item| item.message_id == message_id)
}

fn album_motion_duration(album: &ImageAlbum<'_>, from_message_id: i64, to_message_id: i64) -> f32 {
    match (
        album_position(album, from_message_id),
        album_position(album, to_message_id),
    ) {
        (Some(from), Some(to)) if from.abs_diff(to) <= 1 => 0.18,
        _ => 0.26,
    }
}

fn start_album_motion(
    state: &mut ImageViewerState,
    view: &ImageView<'_>,
    from_message_id: i64,
    start_progress: f32,
    now: f64,
) {
    let Some(album) = view.album.as_ref() else {
        return;
    };
    if from_message_id == view.message_id
        || album_position(album, from_message_id).is_none()
        || album_position(album, view.message_id).is_none()
    {
        state.album_seen_message = Some(view.message_id);
        state.album_seen_group = Some(album.group_id);
        return;
    }
    let duration = album_motion_duration(album, from_message_id, view.message_id)
        * (1.0 - start_progress.clamp(0.0, 0.8)).max(0.35);
    state.album_motion = Some(super::gesture::AlbumMotion::new(
        from_message_id,
        view.message_id,
        start_progress,
        now,
        duration,
    ));
    state.album_seen_message = Some(view.message_id);
    state.album_seen_group = Some(album.group_id);
}

fn advance_image_state(
    state: &mut ImageViewerState,
    view: &ImageView<'_>,
    screen: Rect,
    stage: Rect,
    now: f64,
    actions: &mut Vec<ImageAction>,
) {
    if let Some(pending) = state.pending_switch.take() {
        if view.index == pending.target_index && view.index != pending.from_index {
            state.zoom = MIN_ZOOM;
            state.offset = Vec2::ZERO;
            state.zoom_motion = None;
            state.touch = None;
            let strip_start = match pending.switch {
                ImageSwitch::Gesture {
                    new_page_start,
                    duration,
                    strip_start,
                } => {
                    state.page_offset = new_page_start;
                    state.page_motion = Some(Motion::new(
                        new_page_start,
                        0.0,
                        now,
                        duration.max(0.001),
                    ));
                    strip_start
                }
                ImageSwitch::Step {
                    direction,
                    duration,
                } => {
                    let start = direction as f32 * stage.width();
                    state.page_offset = start;
                    state.page_motion = Some(Motion::new(
                        start,
                        0.0,
                        now,
                        duration.max(0.001),
                    ));
                    0.0
                }
                ImageSwitch::Fade {
                    duration,
                    strip_start,
                } => {
                    state.page_offset = 0.0;
                    state.image_fade = 0.0;
                    state.fade_motion = Some(Motion::new(
                        0.0,
                        1.0,
                        now,
                        duration.max(0.001),
                    ));
                    strip_start
                }
            };
            if pending.from_message_id != view.message_id {
                start_album_motion(state, view, pending.from_message_id, strip_start, now);
            }
        } else if state.page_offset.abs() > 0.5 {
            let duration =
                page_swipe::settle_seconds(state.page_offset.abs(), stage.width(), 0.0);
            state.page_motion = Some(Motion::new(state.page_offset, 0.0, now, duration));
        }
    }

    if let Some(mut motion) = state.page_motion {
        state.page_offset = motion.sample(now);
        if motion.done() {
            state.page_offset = 0.0;
            state.page_motion = None;
        }
    }
    if let Some(mut motion) = state.dismiss_motion {
        state.dismiss_offset = motion.sample(now);
        if motion.done() {
            state.dismiss_motion = None;
            if state.close_after_dismiss {
                state.close_after_dismiss = false;
                actions.push(ImageAction::Close);
            } else {
                state.dismiss_offset = 0.0;
            }
        }
    }
    if let Some(mut motion) = state.zoom_motion {
        let (zoom, offset, done) = motion.sample(now);
        state.zoom = zoom;
        state.offset = offset;
        if done {
            state.zoom_motion = None;
        }
    }
    if let Some(mut motion) = state.fade_motion {
        state.image_fade = motion.sample(now);
        if motion.done() {
            state.image_fade = 1.0;
            state.fade_motion = None;
        }
    }

    let album_target =
        view.album.is_some() && state.ui_visible && album_strip_allowed(view, screen);
    if album_target != state.album_visible_target {
        state.album_visible_target = album_target;
        let to = if album_target { 1.0 } else { 0.0 };
        let distance = (to - state.album_presence).abs().max(0.01);
        state.album_presence_motion = Some(Motion::new(
            state.album_presence,
            to,
            now,
            (ALBUM_ENTER_SECONDS * distance).max(0.04),
        ));
    }
    if let Some(mut motion) = state.album_presence_motion {
        state.album_presence = motion.sample(now);
        if motion.done() {
            state.album_presence = if state.album_visible_target {
                1.0
            } else {
                0.0
            };
            state.album_presence_motion = None;
        }
    }

    match view.album.as_ref() {
        Some(album) => {
            if state.album_seen_group != Some(album.group_id) {
                state.album_motion = None;
                state.album_seen_group = Some(album.group_id);
                state.album_seen_message = None;
            }
            if state.album_seen_message != Some(view.message_id) {
                if let Some(previous) = state
                    .album_seen_message
                    .filter(|previous| *previous != view.message_id)
                {
                    if state.album_motion.is_none() {
                        start_album_motion(state, view, previous, 0.0, now);
                    }
                }
                state.album_seen_message = Some(view.message_id);
            }
        }
        None => {
            state.album_seen_group = None;
            state.album_seen_message = None;
            state.album_motion = None;
        }
    }
}

#[derive(Clone, Copy)]
struct RawTouch {
    id: egui::TouchId,
    phase: TouchPhase,
    pos: Pos2,
}

fn raw_touches(ctx: &egui::Context) -> Vec<RawTouch> {
    ctx.input(|input| {
        input
            .events
            .iter()
            .filter_map(|event| match event {
                egui::Event::Touch {
                    id, phase, pos, ..
                } => Some(RawTouch {
                    id: *id,
                    phase: *phase,
                    pos: *pos,
                }),
                _ => None,
            })
            .collect()
    })
}

fn apply_raw_touch_count(count: &mut u8, samples: &[RawTouch]) {
    for sample in samples {
        match sample.phase {
            TouchPhase::Start => *count = count.saturating_add(1),
            TouchPhase::End | TouchPhase::Cancel => {
                *count = count.saturating_sub(1);
            }
            TouchPhase::Move => {}
        }
    }
}

fn finish_page_touch(
    view: &ImageView<'_>,
    state: &mut ImageViewerState,
    width: f32,
    velocity: Vec2,
    phase: TouchPhase,
    now: f64,
    actions: &mut Vec<ImageAction>,
) {
    let width = width.max(1.0);
    let offset = state.page_offset;
    let direction = if offset < 0.0 {
        -1.0
    } else if offset > 0.0 {
        1.0
    } else {
        0.0
    };
    let progress = (offset.abs() / width).clamp(0.0, 1.0);
    let target = if direction < 0.0 {
        step_target(view, 1)
    } else if direction > 0.0 {
        step_target(view, -1)
    } else {
        None
    };
    if phase == TouchPhase::End
        && target.is_some()
        && page_swipe::release_commits(progress, direction, velocity)
    {
        let new_page_start = offset + if direction < 0.0 { width } else { -width };
        let remaining = (width - offset.abs()).abs().max(1.0);
        let duration = page_swipe::settle_seconds(remaining, width, velocity.x);
        state.pending_switch = Some(PendingImageSwitch {
            from_index: view.index,
            target_index: target.unwrap_or(view.index),
            from_message_id: view.message_id,
            switch: ImageSwitch::Gesture {
                new_page_start,
                duration,
                strip_start: progress,
            },
        });
        actions.push(if direction < 0.0 {
            ImageAction::Next
        } else {
            ImageAction::Previous
        });
        return;
    }
    let duration = page_swipe::settle_seconds(offset.abs(), width, velocity.x);
    if offset.abs() > 0.5 {
        state.page_motion = Some(Motion::new(offset, 0.0, now, duration));
    } else {
        state.page_offset = 0.0;
    }
}

fn finish_dismiss_touch(
    state: &mut ImageViewerState,
    height: f32,
    velocity: Vec2,
    phase: TouchPhase,
    now: f64,
) {
    let height = height.max(1.0);
    let offset = state.dismiss_offset;
    let direction = offset.signum();
    let fast = velocity.y.abs() >= DISMISS_FLING_VELOCITY
        && velocity.y * direction > 0.0;
    let commit = phase == TouchPhase::End
        && direction != 0.0
        && (offset.abs() >= DISMISS_COMMIT_DISTANCE || fast);
    if commit {
        let target = direction * height * 0.68;
        let remaining = (target - offset).abs();
        let duration = page_swipe::settle_seconds(remaining, height, velocity.y)
            .clamp(0.12, 0.34);
        state.dismiss_motion = Some(Motion::new(offset, target, now, duration));
        state.close_after_dismiss = true;
    } else {
        let duration = page_swipe::settle_seconds(offset.abs(), height, velocity.y)
            .clamp(0.10, 0.32);
        if offset.abs() > 0.5 {
            state.dismiss_motion = Some(Motion::new(offset, 0.0, now, duration));
        } else {
            state.dismiss_offset = 0.0;
        }
    }
}

fn process_image_touch(
    ui: &Ui,
    view: &ImageView<'_>,
    state: &mut ImageViewerState,
    stage: Rect,
    caption: Option<&CaptionCard>,
    strip_band: Rect,
    strip_active: bool,
    now: f64,
    actions: &mut Vec<ImageAction>,
) {
    let samples = raw_touches(ui.ctx());
    let touch_frame = crate::ui::components::touch::touch_in_frame(ui.ctx());
    let (multi, any_touches) = ui.input(|input| (input.multi_touch(), input.any_touches()));

    if !touch_frame && !any_touches && state.raw_touches == 0 && !state.pinch_active {
        state.suppress_touch = false;
        state.suppress_click = false;
    }
    if state.dismiss_motion.is_some() {
        apply_raw_touch_count(&mut state.raw_touches, &samples);
        return;
    }

    let screen = ui.ctx().viewport_rect();
    let chrome = chrome_rect(ui.ctx(), screen);
    let top_controls = Rect::from_min_max(
        screen.min,
        Pos2::new(screen.right(), (chrome.top() + 56.0).min(screen.bottom())),
    );
    let (previous, next) = image_nav_buttons(chrome);
    let retry = Rect::from_center_size(
        stage.center() + Vec2::new(0.0, 20.0),
        Vec2::new(92.0, 34.0),
    );
    let ui_visible = state.ui_visible;
    let blocked = |pos: Pos2| {
        if !ui_visible {
            return false;
        }
        top_controls.contains(pos)
            || caption.is_some_and(|card| card.card.contains(pos))
            || (strip_active && strip_band.contains(pos))
            || (view.total > 1 && (previous.contains(pos) || next.contains(pos)))
            || (view.error.is_some() && retry.contains(pos))
    };

    if let Some(info) = multi {
        state.suppress_click = true;
        state.suppress_touch = true;
        state.touch = None;
        apply_raw_touch_count(&mut state.raw_touches, &samples);
        let pinch_allowed = state.page_motion.is_none()
            && view.texture.is_some()
            && stage.contains(info.center_pos)
            && !blocked(info.center_pos);
        if !pinch_allowed {
            if state.pinch_active {
                state.pinch_active = false;
            }
            return;
        }
        if !state.pinch_active {
            state.pinch_active = true;
            state.page_drag_active = false;
            state.zoom_motion = None;
            state.album_motion = None;
            if state.page_offset.abs() > 0.5 {
                let duration =
                    page_swipe::settle_seconds(state.page_offset.abs(), stage.width(), 0.0);
                state.page_motion = Some(Motion::new(state.page_offset, 0.0, now, duration));
            }
        }
        if let Some(texture) = view.texture {
            let size = (
                texture.resolution()[0] as i32,
                texture.resolution()[1] as i32,
            );
            let factor = info.zoom_delta;
            if factor.is_finite() && factor > 0.0 {
                let previous_center = info.center_pos - info.translation_delta;
                let (zoom, offset) = zoom_around(
                    stage,
                    size,
                    state.zoom,
                    state.offset,
                    factor.clamp(0.55, 1.8),
                    previous_center,
                );
                let base = fit_inside(stage, size);
                state.zoom = zoom;
                state.offset = clamp_pan_offset(
                    stage,
                    base,
                    zoom,
                    offset + info.translation_delta,
                );
            }
        }
        state.touch();
        return;
    }

    if state.pinch_active {
        state.pinch_active = false;
        state.touch = None;
        state.suppress_click = true;
        apply_raw_touch_count(&mut state.raw_touches, &samples);
        state.suppress_touch = state.raw_touches > 0;
        if let Some(texture) = view.texture {
            let size = (
                texture.resolution()[0] as i32,
                texture.resolution()[1] as i32,
            );
            let base = fit_inside(stage, size);
            state.offset = clamp_pan_offset(stage, base, state.zoom, state.offset);
        }
        return;
    }

    for sample in samples {
        match sample.phase {
            TouchPhase::Start => {
                state.raw_touches = state.raw_touches.saturating_add(1);
                if state.suppress_touch
                    || state.raw_touches != 1
                    || state.touch.is_some()
                    || state.pending_switch.is_some()
                    || state.page_motion.is_some()
                    || state.fade_motion.is_some()
                    || !stage.contains(sample.pos)
                    || blocked(sample.pos)
                {
                    continue;
                }
                state.zoom_motion = None;
                state.album_motion = None;
                state.page_drag_active = false;
                let mut tracker = VelocityTracker::default();
                tracker.reset(now, sample.pos);
                let pan = view.texture.is_some() && state.zoom > MIN_ZOOM + 0.001;
                state.touch = Some(ImageTouch {
                    id: sample.id,
                    start: sample.pos,
                    last: sample.pos,
                    axis: if pan {
                        ImageTouchAxis::Pan
                    } else {
                        ImageTouchAxis::Undecided
                    },
                    tracker,
                });
            }
            TouchPhase::Move => {
                let Some(mut touch) = state.touch.filter(|touch| touch.id == sample.id) else {
                    continue;
                };
                touch.tracker.add(now, sample.pos);
                let dx = sample.pos.x - touch.start.x;
                let dy = sample.pos.y - touch.start.y;
                let previous = touch.last;
                touch.last = sample.pos;

                if touch.axis == ImageTouchAxis::Undecided {
                    let decided = match page_swipe::decide_axis(dx, dy) {
                        Some(Axis::Horizontal) => Some(ImageTouchAxis::Page),
                        Some(Axis::Vertical) => Some(ImageTouchAxis::Dismiss),
                        Some(Axis::Undecided) | None => None,
                    };
                    if let Some(axis) = decided {
                        touch.axis = axis;
                        state.page_drag_active = axis == ImageTouchAxis::Page;
                        state.touch();
                    } else {
                        state.touch = Some(touch);
                        continue;
                    }
                }

                match touch.axis {
                    ImageTouchAxis::Page => {
                        let offset = dx - dx.signum() * TOUCH_SLOP_PX;
                        state.page_offset = if view.total > 1 {
                            offset
                        } else {
                            rubber_band(offset, stage.width() * 0.30)
                        };
                        state.album_motion = None;
                        state.touch();
                    }
                    ImageTouchAxis::Dismiss => {
                        let limit = stage.height() * 0.62;
                        let damped = if dy.abs() > limit {
                            let sign = dy.signum();
                            sign * (limit
                                + rubber_band(dy.abs() - limit, stage.height() * 0.28))
                        } else {
                            dy
                        };
                        state.dismiss_offset = damped;
                        state.touch();
                    }
                    ImageTouchAxis::Pan => {
                        if let Some(texture) = view.texture {
                            let size = (
                                texture.resolution()[0] as i32,
                                texture.resolution()[1] as i32,
                            );
                            let base = fit_inside(stage, size);
                            state.offset = clamp_pan_offset(
                                stage,
                                base,
                                state.zoom,
                                state.offset + (sample.pos - previous),
                            );
                            state.touch();
                        }
                    }
                    ImageTouchAxis::Undecided => {}
                }
                state.touch = Some(touch);
            }
            TouchPhase::End | TouchPhase::Cancel => {
                state.raw_touches = state.raw_touches.saturating_sub(1);
                let Some(mut touch) = state.touch.filter(|touch| touch.id == sample.id) else {
                    continue;
                };
                touch.tracker.add(now, sample.pos);
                let velocity = if sample.phase == TouchPhase::End {
                    touch.tracker.velocity()
                } else {
                    Vec2::ZERO
                };
                state.touch = None;
                if touch.axis == ImageTouchAxis::Page {
                    state.page_drag_active = false;
                }
                if touch.axis != ImageTouchAxis::Undecided {
                    state.suppress_click = true;
                }
                match touch.axis {
                    ImageTouchAxis::Page => finish_page_touch(
                        view,
                        state,
                        stage.width(),
                        velocity,
                        sample.phase,
                        now,
                        actions,
                    ),
                    ImageTouchAxis::Dismiss => finish_dismiss_touch(
                        state,
                        stage.height(),
                        velocity,
                        sample.phase,
                        now,
                    ),
                    ImageTouchAxis::Pan => {
                        if sample.phase == TouchPhase::End
                            && velocity.length() > 180.0
                            && view.texture.is_some()
                        {
                            let size = view
                                .texture
                                .map(|texture| {
                                    (
                                        texture.resolution()[0] as i32,
                                        texture.resolution()[1] as i32,
                                    )
                                })
                                .unwrap_or((16, 9));
                            let base = fit_inside(stage, size);
                            let target = clamp_pan_offset(
                                stage,
                                base,
                                state.zoom,
                                state.offset + velocity * 0.14,
                            );
                            if (target - state.offset).length() > 0.5 {
                                state.zoom_motion = Some(ZoomMotion::new(
                                    state.zoom,
                                    state.zoom,
                                    state.offset,
                                    target,
                                    now,
                                    0.22,
                                ));
                            }
                        }
                    }
                    ImageTouchAxis::Undecided => {}
                }
            }
        }
    }
}

fn page_image_rect(
    stage: Rect,
    texture: &egui::TextureHandle,
    x_offset: f32,
    y_offset: f32,
    scale: f32,
) -> Rect {
    let size = (
        texture.resolution()[0] as i32,
        texture.resolution()[1] as i32,
    );
    let fitted = fit_inside(stage, size);
    Rect::from_center_size(
        fitted.center() + Vec2::new(x_offset, y_offset),
        fitted.size() * scale,
    )
}

fn paint_image_texture(
    ui: &Ui,
    texture: &egui::TextureHandle,
    rect: Rect,
    alpha: f32,
) {
    let alpha = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::from_rgba_unmultiplied(255, 255, 255, alpha),
    );
}

fn album_layout_for_state(
    view: &ImageView<'_>,
    state: &mut ImageViewerState,
    stage: Rect,
    band: Rect,
    now: f64,
) -> Vec<AlbumLayoutItem> {
    let Some(album) = view.album.as_ref() else {
        return Vec::new();
    };
    let aspects: Vec<f32> = album
        .items
        .iter()
        .map(|item| item.aspect_ratio)
        .collect();
    let fallback = album.current.min(aspects.len().saturating_sub(1));
    let current = album_position(album, view.message_id).unwrap_or(fallback);

    if let Some(motion) = state.album_motion {
        let (progress, done) = motion.sample(now);
        let result = match (
            album_position(album, motion.from_message_id)
                .or(album_position(album, motion.to_message_id)),
            album_position(album, motion.to_message_id)
                .or(album_position(album, motion.from_message_id)),
        ) {
            (Some(from), Some(to)) => {
                let layout_from = album_layout(band, &aspects, from);
                let layout_to = album_layout(band, &aspects, to);
                interpolate_album_layout(&layout_from, &layout_to, progress)
            }
            _ => album_layout(band, &aspects, current),
        };
        if done {
            state.album_motion = None;
        }
        return result;
    }

    if state.page_drag_active && state.page_offset.abs() > 0.5 {
        let direction = if state.page_offset < 0.0 { 1 } else { -1 };
        if let Some(target_index) = step_target(view, direction) {
            if let Some(target) = album
                .items
                .iter()
                .position(|item| item.playlist_index == Some(target_index))
            {
                let progress = (state.page_offset.abs() / stage.width().max(1.0)).clamp(0.0, 1.0);
                let layout_from = album_layout(band, &aspects, current);
                let layout_to = album_layout(band, &aspects, target);
                return interpolate_album_layout(&layout_from, &layout_to, progress);
            }
        }
    }
    album_layout(band, &aspects, current)
}

fn paint_album_strip(
    ui: &mut Ui,
    view: &ImageView<'_>,
    state: &mut ImageViewerState,
    stage: Rect,
    strip_band: Rect,
    now: f64,
    actions: &mut Vec<ImageAction>,
) {
    let Some(album) = view.album.as_ref() else {
        return;
    };
    if state.album_presence <= 0.01 || album.items.len() <= 1 {
        return;
    }
    let presence = ease_out_quint(state.album_presence.clamp(0.0, 1.0));
    let band = strip_band.translate(Vec2::new(0.0, (1.0 - presence) * 12.0));
    ui.painter().rect_filled(
        band,
        CornerRadius::ZERO,
        Color32::from_black_alpha((127.0 * presence).round() as u8),
    );

    let layouts = album_layout_for_state(view, state, stage, band, now);
    let current_message_id = view.message_id;
    ui.scope(|ui| {
        ui.set_clip_rect(band.intersect(ui.ctx().viewport_rect()));
        ui.multiply_opacity(presence);
        for (item, layout) in album.items.iter().zip(layouts.iter()) {
            let rect = layout.image;
            if !rect.intersects(band) {
                continue;
            }
            let painted = avatars::paint(
                ui,
                rect,
                "",
                item.gradient,
                item.photo,
                4,
                false,
                crate::tdlib::queue::Priority::High,
            );
            if !painted {
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::same(4),
                    Color32::from_white_alpha(26),
                );
            }
            if item.kind == AlbumMediaKind::Video {
                let badge_center = Pos2::new(rect.right() - 11.0, rect.bottom() - 11.0);
                ui.painter()
                    .circle_filled(badge_center, 9.0, Color32::from_black_alpha(150));
                icons::paint(
                    ui,
                    icons::Icon::Play,
                    Rect::from_center_size(badge_center, Vec2::splat(9.0)),
                    Color32::WHITE,
                );
            }
            if state.ui_visible && rect.width() > 2.0 {
                let response = ui
                    .interact(
                        rect.intersect(band),
                        egui::Id::unique(("image-album-item", item.message_id)),
                        Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.clicked()
                    && item.message_id != current_message_id
                    && state.pending_switch.is_none()
                {
                    state.touch();
                    if let Some(target_index) = item.playlist_index {
                        if state.dismiss_motion.is_none() {
                            state.pending_switch = Some(PendingImageSwitch {
                                from_index: view.index,
                                target_index,
                                from_message_id: current_message_id,
                                switch: ImageSwitch::Fade {
                                    duration: FADE_SWITCH_SECONDS,
                                    strip_start: 0.0,
                                },
                            });
                        }
                    }
                    actions.push(ImageAction::SelectAlbumItem {
                        message_id: item.message_id,
                        playlist_index: item.playlist_index,
                    });
                }
            }
        }
    });
}

pub fn show_image(
    ui: &mut Ui,
    view: &ImageView<'_>,
    state: &mut ImageViewerState,
) -> Vec<ImageAction> {
    let mut actions = Vec::new();
    let ctx = ui.ctx().clone();
    let screen = ctx.viewport_rect();
    let chrome = chrome_rect(&ctx, screen);
    let stage = image_stage(view, screen, chrome);
    let strip_allowed = album_strip_allowed(view, screen);
    let strip_band = album_strip_band(screen, chrome);
    let ui_was_visible = state.ui_visible;
    let now = ctx.input(|input| input.time);

    let pointer_moved = ctx.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::PointerMoved(_)))
    });
    if pointer_moved && !crate::ui::components::touch::touch_in_frame(&ctx) {
        state.touch();
    }
    if state.ui_visible
        && !ui_hold()
        && !state.pinch_active
        && state.touch.is_none()
        && state
            .last_interaction
            .is_some_and(|at| at.elapsed() >= IDLE_TIMEOUT)
    {
        state.ui_visible = false;
    }

    advance_image_state(state, view, screen, stage, now, &mut actions);

    let mut shortcut_used = false;
    if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        shortcut_used = true;
        actions.push(ImageAction::Close);
    }
    if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)) {
        shortcut_used = true;
        if prepare_step_switch(state, view, -1) {
            actions.push(ImageAction::Previous);
        }
    }
    if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)) {
        shortcut_used = true;
        if prepare_step_switch(state, view, 1) {
            actions.push(ImageAction::Next);
        }
    }
    if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F)) {
        shortcut_used = true;
        state.fullscreen = !state.fullscreen;
        actions.push(ImageAction::Fullscreen(state.fullscreen));
    }
    if shortcut_used {
        state.touch();
    }

    egui::Area::new(egui::Id::unique("tdeeeg-image-viewer"))
        .fixed_pos(screen.min)
        .order(egui::Order::Foreground)
        .show(&ctx, |ui| {
            ui.set_clip_rect(screen);
            ui.set_min_size(screen.size());

            let caption_bottom = if strip_allowed {
                strip_band.top() - 10.0
            } else {
                chrome.bottom() - 16.0
            };
            let caption = if state.ui_visible {
                CaptionCard::layout(
                    ui,
                    stage,
                    view.caption,
                    caption_bottom,
                    CAPTION_MAX_W,
                    true,
                )
            } else {
                None
            };

            process_image_touch(
                ui,
                view,
                state,
                stage,
                caption.as_ref(),
                strip_band,
                strip_allowed,
                now,
                &mut actions,
            );

            let background = ui.interact(
                screen,
                egui::Id::unique("tdeeeg-image-viewer-bg"),
                Sense::click(),
            );
            let over_album = strip_allowed
                && state.album_presence > 0.05
                && background
                    .interact_pointer_pos()
                    .is_some_and(|pos| strip_band.contains(pos));
            if background.clicked() && !state.suppress_click && !over_album {
                if ui_was_visible {
                    actions.push(ImageAction::Close);
                } else {
                    state.touch();
                }
            }

            let backdrop = backdrop_fill();
            let fade = dismiss_backdrop_alpha(state.dismiss_offset, screen.height());
            ui.painter().rect_filled(
                screen,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(
                    backdrop.r(),
                    backdrop.g(),
                    backdrop.b(),
                    (backdrop.a() as f32 * fade).round().clamp(0.0, 255.0) as u8,
                ),
            );

            let dismiss_scale = dismiss_scale(state.dismiss_offset, screen.height());
            if let Some(texture) = view.texture {
                let size = (
                    texture.resolution()[0] as i32,
                    texture.resolution()[1] as i32,
                );
                let base = fit_inside(stage, size);

                if state.touch.is_none() && !state.pinch_active {
                    if let Some(pointer) = ui
                        .input(|input| input.pointer.hover_pos())
                        .filter(|pos| stage.contains(*pos))
                    {
                        let (scroll, zoom_factor) = ui.input(|input| {
                            (
                                input.smooth_scroll_delta.y,
                                if input.multi_touch().is_some() {
                                    1.0
                                } else {
                                    input.zoom_delta()
                                },
                            )
                        });
                        let over_caption =
                            caption.as_ref().is_some_and(|card| card.card.contains(pointer));
                        let over_strip = strip_allowed
                            && state.album_presence > 0.05
                            && strip_band.contains(pointer);
                        let (previous, next) = image_nav_buttons(chrome);
                        let over_controls = state.ui_visible
                            && (previous.contains(pointer) || next.contains(pointer));
                        if !over_caption
                            && !over_strip
                            && !over_controls
                            && state.zoom_motion.is_none()
                        {
                            let factor = if (zoom_factor - 1.0).abs() > 0.001 {
                                zoom_factor
                            } else if scroll.abs() > 0.5 {
                                scroll_zoom_factor(scroll)
                            } else {
                                1.0
                            };
                            if (factor - 1.0).abs() > 0.001 {
                                let (zoom, offset) = zoom_around(
                                    stage,
                                    size,
                                    state.zoom,
                                    state.offset,
                                    factor,
                                    pointer,
                                );
                                state.zoom = zoom;
                                state.offset = offset;
                                state.touch();
                            }
                        }
                    }
                }

                if (state.zoom - MIN_ZOOM).abs() < 0.001 && state.page_offset.abs() > 0.5 {
                    if let Some(previous_texture) = view.previous_texture {
                        let rect = page_image_rect(
                            stage,
                            previous_texture,
                            state.page_offset - stage.width(),
                            state.dismiss_offset,
                            dismiss_scale,
                        );
                        paint_image_texture(ui, previous_texture, rect, state.image_fade);
                    }
                    if let Some(next_texture) = view.next_texture {
                        let rect = page_image_rect(
                            stage,
                            next_texture,
                            state.page_offset + stage.width(),
                            state.dismiss_offset,
                            dismiss_scale,
                        );
                        paint_image_texture(ui, next_texture, rect, state.image_fade);
                    }
                }

                let zoomed = zoomed_rect(stage, size, state.zoom, state.offset);
                let image = Rect::from_center_size(
                    zoomed.center()
                        + Vec2::new(state.page_offset, state.dismiss_offset),
                    zoomed.size() * dismiss_scale,
                );
                paint_image_texture(ui, texture, image, state.image_fade);
                let response = ui.interact(
                    image.intersect(screen),
                    egui::Id::unique("media-viewer-image"),
                    Sense::click_and_drag(),
                );
                if response.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                } else if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                }
                if !crate::ui::components::touch::touch_in_frame(ui.ctx()) {
                    if response.dragged()
                        && state.pending_switch.is_none()
                        && state.page_motion.is_none()
                        && state.dismiss_motion.is_none()
                    {
                        if state.zoom > MIN_ZOOM + 0.001 {
                            let delta = ui.input(|input| input.pointer.delta());
                            state.offset =
                                clamp_pan_offset(stage, base, state.zoom, state.offset + delta);
                        } else if let Some(total) = response.total_drag_delta() {
                            if total.x.abs() >= total.y.abs() {
                                let x = if view.total > 1 && total.x.abs() > TOUCH_SLOP_PX {
                                    total.x - total.x.signum() * TOUCH_SLOP_PX
                                } else if view.total > 1 {
                                    0.0
                                } else {
                                    rubber_band(total.x, stage.width() * 0.30)
                                };
                                state.page_offset = x;
                                state.dismiss_offset = 0.0;
                                state.page_drag_active = x.abs() > 0.5;
                            } else {
                                state.page_offset = 0.0;
                                state.page_drag_active = false;
                                state.dismiss_offset = total.y;
                            }
                            state.album_motion = None;
                            state.touch();
                        }
                    }
                    if response.drag_stopped() && state.dismiss_motion.is_none() {
                        let velocity = ui.input(|input| input.pointer.velocity());
                        if state.page_drag_active {
                            state.page_drag_active = false;
                            finish_page_touch(
                                view,
                                state,
                                stage.width(),
                                velocity,
                                TouchPhase::End,
                                now,
                                &mut actions,
                            );
                        } else if state.dismiss_offset.abs() > 0.5 {
                            finish_dismiss_touch(
                                state,
                                stage.height(),
                                velocity,
                                TouchPhase::End,
                                now,
                            );
                        }
                    }
                }
                if response.double_clicked()
                    && state.pending_switch.is_none()
                    && state.dismiss_motion.is_none()
                {
                    let anchor = response
                        .interact_pointer_pos()
                        .filter(|pos| stage.contains(*pos))
                        .unwrap_or(image.center());
                    let (to_zoom, to_offset) =
                        if state.zoom > MIN_ZOOM + 0.001 {
                            (MIN_ZOOM, Vec2::ZERO)
                        } else {
                            zoom_around(
                                stage,
                                size,
                                state.zoom,
                                state.offset,
                                DOUBLE_TAP_ZOOM,
                                anchor,
                            )
                        };
                    state.zoom_motion = Some(ZoomMotion::new(
                        state.zoom,
                        to_zoom,
                        state.offset,
                        to_offset,
                        now,
                        DOUBLE_TAP_SECONDS,
                    ));
                    state.touch();
                }
                if response.clicked()
                    && !state.suppress_click
                    && crate::ui::components::touch::touch_in_frame(ui.ctx())
                    && state.page_offset.abs() <= 0.5
                    && state.dismiss_offset.abs() <= 0.5
                {
                    state.toggle_ui(ui_was_visible);
                }
            } else if let Some(error) = view.error {
                let center = stage.center();
                ui.painter().text(
                    center + Vec2::new(0.0, -18.0),
                    Align2::CENTER_CENTER,
                    error,
                    FontId::proportional(14.0),
                    theme::text_primary(),
                );
                let retry =
                    Rect::from_center_size(center + Vec2::new(0.0, 20.0), Vec2::new(92.0, 34.0));
                if stage_button(ui, retry, "Retry").clicked() {
                    state.touch();
                    actions.push(ImageAction::Retry);
                }
            } else {
                const SPINNER: f32 = 48.0;
                let center = stage.center();
                ui.painter().rect_filled(
                    Rect::from_center_size(center, Vec2::splat(SPINNER + 32.0)),
                    CornerRadius::same(16),
                    Color32::from_black_alpha(120),
                );
                widgets::spinner_styled_at(
                    ui,
                    Rect::from_center_size(center, Vec2::splat(SPINNER)),
                    view.loading_style,
                );
            }
            if state.ui_visible {
                if !view.title.trim().is_empty() {
                    let top = Rect::from_min_size(
                        chrome.min + Vec2::new(64.0, 10.0),
                        Vec2::new((chrome.width() - 128.0).max(40.0), 38.0),
                    );
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(top));
                    child.add(
                        egui::Label::new(
                            RichText::new(view.title)
                                .size(13.0)
                                .color(theme::text_primary()),
                        )
                        .truncate(),
                    );
                }
                let close =
                    Rect::from_min_size(chrome.min + Vec2::new(12.0, 12.0), Vec2::splat(32.0));
                if circle_button(
                    ui,
                    close,
                    icons::Icon::Close,
                    Color32::from_black_alpha(150),
                )
                .clicked()
                {
                    state.touch();
                    actions.push(ImageAction::Close);
                }
                if state.zoom > MIN_ZOOM + 0.001 {
                    ui.painter().text(
                        chrome.right_top() + Vec2::new(-20.0, 26.0),
                        Align2::RIGHT_CENTER,
                        format!("{}%", (state.zoom * 100.0).round() as i32),
                        FontId::monospace(12.0),
                        theme::text_muted(),
                    );
                }
                if view.total > 1 {
                    let (previous, next) = image_nav_buttons(chrome);
                    if circle_button_sized(
                        ui,
                        previous,
                        icons::Icon::ChevronLeft,
                        Color32::from_black_alpha(80),
                        24.0,
                    )
                    .clicked()
                        && prepare_step_switch(state, view, -1)
                    {
                        actions.push(ImageAction::Previous);
                    }
                    if circle_button_sized(
                        ui,
                        next,
                        icons::Icon::ChevronRight,
                        Color32::from_black_alpha(80),
                        24.0,
                    )
                    .clicked()
                        && prepare_step_switch(state, view, 1)
                    {
                        actions.push(ImageAction::Next);
                    }
                    ui.painter().text(
                        chrome.left_top() + Vec2::new(64.0, 62.0),
                        Align2::LEFT_CENTER,
                        format!("{} / {}", view.index + 1, view.total),
                        FontId::proportional(12.0),
                        theme::text_faint(),
                    );
                }
                if let Some(caption) = caption.as_ref() {
                    caption.paint(ui);
                }
            } else {
                let _ = caption;
            }

            paint_album_strip(
                ui,
                view,
                state,
                stage,
                strip_band,
                now,
                &mut actions,
            );
        });
    if state.is_animating() {
        ctx.request_repaint();
    } else {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    actions
}
