//! 两步验证页（AuthorizationStateWaitPassword）。
//!
//! 顶部 AuthorizationStateWaitPassword.tgs
//! + 密码输入（可切换显示）+ 错误抖动。
//!
//! 密码猴的帧交互按手工约定的帧序列播放：
//! 空态第 1 帧、捂眼第 40 帧、偷看第 56 帧；这里用 lottie-player 的 Player 自己驱动
//! （没有小动画的中间态用正放/倒放补间，到目标帧后 pause + seek 精确停住）。
//!
//! 密码内容 / 明文开关 / pending / 抖动截止时间都在 auth::AuthSession 里；
//! 播放器实例是纯渲染瞬态，放在本文件的 thread_local 里，PasswordPage 保持空结构体。

use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, FontId, Key, Layout, Pos2, Rect, RichText, Sense,
    Stroke, StrokeKind, TextEdit, TextureHandle, TextureOptions, Ui, UiBuilder, Vec2,
};
use lottie_player::{AnimCache, GlobalLimits, Player};

use crate::auth::{AuthAction, AuthPending, AuthSession};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::loaders;

/// 内容列宽。
const COL_W: f32 = 360.0;
/// 顶部贴纸边长。
const ART: f32 = 160.0;
/// 密码猴动画（assets/animations/AuthorizationStateWaitPassword.tgs）。
const ART_PATH: &str = "assets/animations/AuthorizationStateWaitPassword.tgs";
/// 密码猴帧标记（usePasswordMonkey：文件内无 markers，手工约定）。
const FRAME_EMPTY: u32 = 1;
const FRAME_CLOSE: u32 = 40;
const FRAME_PEEK: u32 = 56;
/// 密码猴的帧缓存预算（只放这一张贴纸，16MiB 足够）。
const FRAME_BUDGET: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub struct PasswordPage;

pub fn ui(_page: &mut PasswordPage, ui: &mut Ui, auth: &mut AuthSession) -> Vec<AuthAction> {
    let mut actions = Vec::new();
    let now = Instant::now();

    // 密码错误：App 负责 toast + 抖动起始时间；同时清空输入、收起明文。
    // 只在抖动开始的那一帧清一次，避免用户在抖动期间重新输入又被清掉。
    let shaking = auth.is_shaking(now);
    let shaking_id = egui::Id::unique("login_password_shaking");
    let was_shaking = ui
        .ctx()
        .data_mut(|data| data.get_temp::<bool>(shaking_id))
        .unwrap_or(false);
    if shaking && !was_shaking {
        auth.password.clear();
        auth.show_password = false;
    }
    ui.ctx()
        .data_mut(|data| data.insert_temp(shaking_id, shaking));

    let avail = ui.available_rect_before_wrap();
    let desc = crate::i18n::tr(
        "LoginPasswordText",
        "LoginPasswordText",
    );
    // 有恢复邮箱时按钮下方多一条「忘记密码？」文字链（12pt 间距 + 约 20pt 行高）。
    let has_recovery = auth
        .password_info()
        .map(|info| info.has_recovery_email)
        .unwrap_or(false);
    // 垂直居中：按 间距量内容总高（160 + 8 + 标题 + 8 + 说明 + 8 + 40 + 8 + 40
    // + 恢复链接）。
    let title = crate::i18n::tr("LoginPassword", "UseProxyPassword");
    let title_h = text_height(ui, &title, 20.0, COL_W);
    let desc_h = text_height(ui, &desc, 14.0, COL_W);
    let total_h = ART
        + 8.0
        + title_h
        + 8.0
        + desc_h
        + 8.0
        + 40.0
        + 8.0
        + 40.0
        + if has_recovery { 12.0 + 20.0 } else { 0.0 };
    let top = avail.top() + ((avail.height() - total_h) * 0.5).max(10.0);
    let col = Rect::from_min_size(
        Pos2::new(avail.center().x - COL_W * 0.5, top),
        Vec2::new(COL_W, total_h),
    );

    // 密码猴目标帧：空 → 第 1 帧；有密码未揭示 → 捂眼（40）；显示密码 → 偷看（56）
    let target = if auth.password.is_empty() {
        FRAME_EMPTY
    } else if auth.show_password {
        FRAME_PEEK
    } else {
        FRAME_CLOSE
    };
    // 抖动位移：±6pt 衰减正弦（keyframes 0%→100% 振幅递减，420ms）
    let dx = if shaking {
        shake_offset(now, auth.shake_until)
    } else {
        0.0
    };
    let pending = auth.is_pending();

    ui.scope_builder(
        UiBuilder::new()
            .max_rect(col)
            .layout(Layout::top_down(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;

            // 顶部 160 方框：密码猴（素材缺失时 Lock 兜底）
            let (art_rect, _) = ui.allocate_exact_size(Vec2::splat(ART), Sense::hover());
            match draw_monkey(ui, art_rect, target) {
                Some(animating) => {
                    if animating {
                        ui.ctx()
                            .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
                    }
                }
                None => lock_fallback(ui, art_rect),
            }
            ui.add_space(8.0);
            ui.label(
                RichText::new(&title)
                    .size(20.0)
                    .strong()
                    .color(theme::text_primary()),
            );
            ui.add_space(8.0);
            ui.label(RichText::new(&desc).size(14.0).color(theme::text_muted()));
            ui.add_space(8.0);

            // 密码输入行：抖动时整行（输入框 + 眼睛钮 + 描边）平移，命中区域跟着走
            let (row_rect, _) = ui.allocate_exact_size(Vec2::new(COL_W, 40.0), Sense::hover());
            let draw_rect = row_rect.translate(Vec2::new(dx, 0.0));
            let input = password_input(ui, draw_rect, auth, shaking, pending);

            // Enter 提交
            if input.enter && !auth.password.is_empty() && !pending {
                let password = auth.password.clone();
                auth.set_pending(AuthPending::Password);
                actions.push(AuthAction::CheckPassword(password));
            }

            // 「下一步」按钮
            ui.add_space(8.0);
            let enabled = !auth.password.is_empty() && !auth.is_pending();
            let clicked = submit_button(ui, auth.is_pending(), enabled);
            if clicked && enabled {
                let password = auth.password.clone();
                auth.set_pending(AuthPending::Password);
                actions.push(AuthAction::CheckPassword(password));
            }

            // 没有找回入口；TDLib 支持恢复邮箱验证码，这里 补上。
            if has_recovery {
                ui.add_space(12.0);
                let label = crate::i18n::tr("ForgotPassword", "ForgotPassword");
                let link = ui.add_enabled(
                    !pending,
                    egui::Label::new(RichText::new(label).size(13.0).color(theme::brand()))
                        .sense(Sense::click()),
                );
                if link.hovered() && !pending {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if link.clicked() && !pending {
                    auth.set_pending(AuthPending::PasswordRecovery);
                    actions.push(AuthAction::RequestPasswordRecovery);
                }
            }
        },
    );

    if shaking {
        ui.ctx()
            .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
    }
    actions
}

/// 密码输入行的绘制结果。
struct InputOutcome {
    /// 这一帧在输入框里按了 Enter。
    enter: bool,
}

/// 画密码行：左侧输入框（可切换明文）+ 右侧 36x36 眼睛按钮。
fn password_input(
    ui: &mut Ui,
    rect: Rect,
    auth: &mut AuthSession,
    shaking: bool,
    pending: bool,
) -> InputOutcome {
    let masked = !auth.show_password;
    let hint = auth
        .password_info()
        .map(|info| info.hint.clone())
        .filter(|hint| !hint.is_empty())
        .unwrap_or_else(|| "UseProxyPassword".to_owned());
    // pl-3 12pt / 右侧 36pt 眼睛钮 + pr-1 4pt
    let field = Rect::from_min_max(
        Pos2::new(rect.left() + 12.0, rect.top()),
        Pos2::new(rect.right() - 40.0, rect.bottom()),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(field)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let mut edit = TextEdit::singleline(&mut auth.password)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::same(0))
        .desired_width(field.width())
        .font(FontId::proportional(14.0))
        .text_color(theme::text_primary())
        .hint_text(RichText::new(hint).color(theme::text_faint()));
    if masked {
        edit = edit.password(true);
    }
    let response = child.add_enabled(!pending, edit);
    autofocus_once(ui, &response, "login_password_autofocus");

    // 眼睛按钮：隐藏时是「划掉的眼睛」，显示时是睁眼
    let eye_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 4.0 - 18.0, rect.center().y),
        Vec2::splat(36.0),
    );
    let eye = ui.interact(
        eye_rect,
        egui::Id::unique("login_password_eye"),
        Sense::click(),
    );
    let hovered = eye.hovered();
    let icon = if auth.show_password {
        Icon::Eye
    } else {
        Icon::EyeOff
    };
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(eye_rect.center(), Vec2::splat(18.0)),
        if hovered {
            theme::text_primary()
        } else {
            theme::text_faint()
        },
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // toggleReveal：密码为空时点眼睛无效
    if eye.clicked() && !auth.password.is_empty() {
        auth.show_password = !auth.show_password;
    }

    // 描边画在控件之后：抖动时红色，聚焦/有内容时品牌色，否则普通分隔线
    let border = if shaking {
        theme::error()
    } else if response.has_focus() || !auth.password.is_empty() {
        theme::brand()
    } else {
        theme::divider()
    };
    ui.painter()
        .rect_stroke(rect, 10.0, Stroke::new(1.0, border), StrokeKind::Inside);

    InputOutcome {
        enter: (response.has_focus() || response.lost_focus())
            && ui.input(|input| input.key_pressed(Key::Enter)),
    }
}

/// 「下一步」主按钮：40pt、圆角 10、全宽；pending 时微型加载指示 + 「提交中…」。
fn submit_button(ui: &mut Ui, pending: bool, enabled: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(COL_W, 40.0), Sense::click());
    let fill = if !enabled {
        theme::hover_bg()
    } else if response.hovered() {
        theme::blend(theme::brand(), Color32::BLACK, 0.12)
    } else {
        theme::brand()
    };
    ui.painter().rect_filled(rect, 10.0, fill);
    let text_color = if enabled {
        theme::on_brand()
    } else {
        theme::text_faint()
    };
    if pending {
        let font = FontId::proportional(14.0);
        let label = ui
            .painter()
            .layout_no_wrap(crate::i18n::tr_owned("own.common.submitting"), font, text_color);
        let spinner = 14.0;
        let gap = 6.0;
        let total = spinner + gap + label.size().x;
        let left = rect.center().x - total * 0.5;
        let spinner_rect = Rect::from_center_size(
            Pos2::new(left + spinner * 0.5, rect.center().y),
            Vec2::splat(spinner),
        );
        // 灰底上的加载指示：深色主题用白色，浅色主题白点几乎看不见，改用品牌色
        let spinner_color = if theme::is_dark() {
            Color32::WHITE
        } else {
            theme::brand()
        };
        loaders::paint_indeterminate(ui, spinner_rect, spinner_color);
        ui.painter().galley(
            Pos2::new(left + spinner + gap, rect.center().y - label.size().y * 0.5),
            label,
            text_color,
        );
    } else {
        let label = crate::i18n::tr("Next", "Next");
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(14.0),
            text_color,
        );
    }
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    enabled && response.clicked()
}

// ── 密码猴：lottie-player 帧控制运行时（thread_local，只在 UI 线程用）──────

struct Monkey {
    player: Player,
    texture: Option<TextureHandle>,
    uploaded_res: u32,
    /// 当前停帧目标（正放/倒放动画的终点）。
    target: u32,
}

struct MonkeySlot {
    tried: bool,
    monkey: Option<Monkey>,
}

thread_local! {
    /// 密码猴播放器：解析/渲染都在 UI 线程，页面切换后保留，切回来不用重新解析。
    static MONKEY: RefCell<MonkeySlot> = const {
        RefCell::new(MonkeySlot {
            tried: false,
            monkey: None,
        })
    };
}

/// 画密码猴，返回是否还在动画中（需要继续要帧）；素材缺失返回 None。
fn draw_monkey(ui: &Ui, rect: Rect, target: u32) -> Option<bool> {
    MONKEY.with(|cell| {
        let mut slot = cell.borrow_mut();
        if !slot.tried {
            slot.tried = true;
            slot.monkey = load_monkey();
        }
        let monkey = slot.monkey.as_mut()?;

        let ppp = ui.ctx().pixels_per_point();
        let _ = monkey
            .player
            .set_display(ART.round() as u32, ART.round() as u32, ppp);
        // 目标帧变化：从当前帧正放/倒放到目标帧后停住
        let mut force_render = false;
        if monkey.target != target {
            monkey.target = target;
            let from = monkey.player.frame();
            if from == target {
                monkey.player.pause();
                monkey.player.set_stop_frame(None);
                monkey.player.seek(target);
                force_render = true;
            } else if target > from {
                monkey.player.set_stop_frame(Some(target));
                monkey.player.play_from(from);
            } else {
                monkey.player.set_stop_frame(Some(target));
                monkey.player.play_reverse_from(from);
            }
        }

        let dt = ui.input(|input| input.stable_dt).clamp(0.0, 0.1);
        let tick = monkey.player.advance(Duration::from_secs_f32(dt));
        let mut animating = monkey.player.is_playing();
        let stopped = tick.stopped || tick.finished;
        if stopped {
            // 精确落到目标帧（hardStopAt：先 pause 再 seek）
            let target = monkey.target;
            monkey.player.pause();
            monkey.player.set_stop_frame(None);
            monkey.player.seek(target);
        }
        animating &= !stopped;

        let resolution = monkey.player.resolution();
        let rebuild = monkey.texture.is_none() || monkey.uploaded_res != resolution;
        if tick.changed || rebuild || force_render || stopped {
            match monkey.player.render() {
                Ok(frame) => {
                    let image = ColorImage::from_rgba_premultiplied(
                        [frame.width as usize, frame.height as usize],
                        &frame.to_rgba_premultiplied8(),
                    );
                    if rebuild {
                        // 换分辨率时重建纹理：TextureHandle::set 不保证跨尺寸可用
                        monkey.texture = Some(ui.ctx().load_texture(
                            "login_password_monkey",
                            image,
                            TextureOptions::LINEAR,
                        ));
                    } else if let Some(texture) = &mut monkey.texture {
                        texture.set(image, TextureOptions::LINEAR);
                    }
                    monkey.uploaded_res = resolution;
                }
                Err(err) => eprintln!("[login_password] 密码猴渲染失败: {err}"),
            }
        }

        if let Some(texture) = &monkey.texture {
            ui.painter().image(
                texture.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            return None;
        }
        Some(animating)
    })
}

/// 创建密码猴播放器（暂停态；目标帧由页面驱动）。素材缺失 / 解析失败返回 None。
fn load_monkey() -> Option<Monkey> {
    // 不能只用 `std::fs::read`：Android 的 assets 在 APK 里，不是文件系统路径，
    // 那样会永远返回 Err，密码猴一直退化成「动画素材缺失」的锁图标（真机实测）。
    // 先试工作目录（调试时可直接换素材），再退到内置资源（桌面 <exe>/assets、
    // Android 走 AAssetManager）。
    let bytes = match std::fs::read(ART_PATH) {
        Ok(bytes) => bytes,
        Err(_) => crate::assets::bytes(ART_PATH).to_vec(),
    };
    if bytes.is_empty() {
        return None;
    }
    let cache = Arc::new(Mutex::new(AnimCache::new(
        GlobalLimits {
            max_fps: 60,
            max_size: 512,
        },
        FRAME_BUDGET,
    )));
    let source = {
        let mut guard = cache.lock().unwrap_or_else(|poison| poison.into_inner());
        guard.load(&bytes).ok()?
    };
    let mut player = Player::new(Arc::clone(&cache), source);
    // 手动停帧：不循环，目标帧由页面驱动
    player.set_looping(false);
    player.pause();
    Some(Monkey {
        player,
        texture: None,
        uploaded_res: 0,
        target: FRAME_EMPTY,
    })
}

/// 素材缺失时的兜底：锁图标 + 一行灰字。
fn lock_fallback(ui: &Ui, rect: Rect) {
    icons::paint(
        ui,
        Icon::Lock,
        Rect::from_center_size(
            Pos2::new(rect.center().x, rect.center().y - 10.0),
            Vec2::splat(72.0),
        ),
        theme::text_faint(),
    );
    ui.painter().text(
        Pos2::new(rect.center().x, rect.center().y + 50.0),
        Align2::CENTER_CENTER,
        "动画素材缺失",
        FontId::proportional(12.0),
        theme::text_faint(),
    );
}

/// 抖动位移（pt）：420ms 内 ±6pt 的衰减正弦，首尾都回 0。
fn shake_offset(now: Instant, until: Option<Instant>) -> f32 {
    let Some(until) = until else {
        return 0.0;
    };
    let remain = until.saturating_duration_since(now).as_secs_f32();
    let elapsed = (0.420 - remain).clamp(0.0, 0.420);
    let t = elapsed / 0.420;
    6.0 * (1.0 - t) * (t * std::f32::consts::TAU * 2.0).sin()
}

/// 首次进入页面时把焦点放到密码框。
fn autofocus_once(ui: &Ui, response: &egui::Response, key: &str) {
    let id = egui::Id::unique(key);
    let done = ui
        .ctx()
        .data_mut(|data| data.get_temp::<bool>(id))
        .unwrap_or(false);
    if !done {
        response.request_focus();
        ui.ctx().data_mut(|data| data.insert_temp(id, true));
    }
}

/// 单行文字在给定宽度下换行后的高度（用于内容列垂直居中）。
fn text_height(ui: &Ui, text: &str, size: f32, wrap: f32) -> f32 {
    ui.painter()
        .layout(
            text.to_owned(),
            FontId::proportional(size),
            theme::text_primary(),
            wrap,
        )
        .size()
        .y
}
