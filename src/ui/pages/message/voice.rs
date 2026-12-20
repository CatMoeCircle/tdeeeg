//! 语音条 / 圆视频（messageVoiceNote / messageVideoNote）。
//!
//! - 语音条（video_note = false，Bubble）：48pt 播放圆钮（右下 16pt 下载角标）+ 5-bit 波形，
//! 波形按播放进度分两段透明度（已播 100% / 未播 40%），播放中显示剩余时长、
//!   未播放显示总时长，未听时保留品牌色圆点；带识别文本时右侧是 24x32 品牌色浅底「转文字」
//!   小按钮，点击展开 / 收起识别文本块（纯视觉）。
//! - 圆视频（video_note = true，Standalone）：128pt 圆形占位 + Video 图标、播放钮、
//!   时长 / 观看数 / 时间胶囊与圆环进度。TDLib 模型没有内联封面，点击后由 App 打开
//!   GStreamer 查看器；本地文件未就绪 / 失败时显示重试状态。
//!
//! 播放进度只读 App 的 GStreamer Snapshot；没有真实会话时保持静止，不按墙钟伪造进度。
//!
//! 布局注意：出站消息的气泡内容区是 right_to_left 布局，直接 ui.horizontal 会继承反方向
//! 布局并按 available_width 铺满气泡。所以卡片一律 allocate_ui_with_layout(固定宽度, 显式 LTR)，
//! 宽度只由内容（播放钮 + 波形宽度 / 圆视频直径）决定，不随气泡拉长。
//!
//! 契约见 ui/message/mod.rs 模块文档：命中本部件负责的类型时绘制并返回 true。

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, vec2, Align, Color32, CornerRadius, CursorIcon, FontId, Layout, Rect, RichText, Sense,
    Stroke, Ui, Vec2,
};

use crate::store::message::{MessageContent, MessageView, VoiceItem};
use crate::theme;
use crate::ui::components::icons::{self, Icon};

use super::{clock_text, duration_text};

/// 播放圆钮直径 48。
const PLAY_BTN: f32 = 48.0;
/// 波形区高度 24。
const WAVE_H: f32 = 24.0;
/// 单根波形条宽度 2。
const BAR_W: f32 = 2.0;
/// 波形条间距 2。
const BAR_GAP: f32 = 2.0;
/// 波形条最短高度（Math.max(3, ...)）。
const BAR_MIN: f32 = 3.0;
/// 波形条最高高度（round(v / 31 * 18)）。
const BAR_MAX: f32 = 18.0;
/// 圆视频直径（noteSize 128；气泡上限 460 内放得下）。
const VIDEO_NOTE: f32 = 128.0;
/// 放大后的圆视频直径（noteSize 展开 280）。
const VIDEO_NOTE_EXPANDED: f32 = 280.0;
/// 展开 / 收起圆钮直径 24。
const NOTE_EXPAND_BTN: f32 = 24.0;
/// 圆视频展开状态在 ctx.data 里的 key 前缀（纯视觉状态，按消息 id 区分）。
const NOTE_EXPANDED_KEY: &str = "msg-video-note-expanded";
/// 环形拖动的进行中标记（按消息 id 区分；存在即表示正按在环上拖）。
const NOTE_RING_ACTIVE_KEY: &str = "msg-video-note-ring";
/// 环形命中带半宽（pt）：命中圆是 stroke-width=8 的透明圆（viewBox 100 → 实际按
/// noteSize/100 缩放），280pt 下约 22pt 宽，半宽取 11。圆心点击要穿透到播放键，所以
/// 命中只有这一圈，不是整个圆面。
const NOTE_RING_BAND: f32 = 11.0;
/// 进度环离圆盘边缘的内缩（pt），轨道端点也按它算，鼠标位置才对得上画面。
const NOTE_RING_INSET: f32 = 3.0;
/// 播放钮 / 波形列 / 转文字按钮之间的间距 8。
const GAP: f32 = 8.0;
/// 时长文字与未听圆点之间 4。
const DOT_GAP: f32 = 4.0;
/// 未听圆点直径 6。
const DOT: f32 = 6.0;
/// 转文字按钮宽 32。
const TRANSCRIBE_W: f32 = 32.0;
/// 转文字按钮高 24。
const TRANSCRIBE_H: f32 = 24.0;
/// 播放圆钮右下下载角标直径 16。
const BADGE: f32 = 16.0;
/// 识别文本最大宽度（不把气泡拉满）。
const TRANSCRIPT_MAX: f32 = 320.0;
/// 识别文本字号。
const TRANSCRIPT_SIZE: f32 = 13.5;
/// 识别文本展开状态在 ctx.data 里的 key 前缀（纯视觉状态，按消息 id 区分）。
const TRANSCRIPT_KEY: &str = "msg-demo-transcript";
/// 识别请求的本地兜底超时：TDLib 一条 content 更新都不推时不能让气泡一直转圈。
const RECOGNITION_TIMEOUT: Duration = Duration::from_secs(20);
pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    match &msg.content {
        MessageContent::Voice(item) if item.video_note => {
            // 圆视频的识别文本挂在圆盘下方（识别结果不挤进圆盘）。气泡内容是
            // top_down 布局，直接顺序画即可；外面不要再套一层容器，否则圆盘会把气泡撑满。
            let ctx = ui.ctx().clone();
            let (open, pending, transcript) = transcript_view_state(&ctx, item, msg.id as u64);
            video_note(ui, msg, item);
            if open {
                draw_transcript_block(ui, TRANSCRIPT_MAX, transcript, pending, &ctx);
            }
            true
        }
        MessageContent::Voice(item) => {
            voice_note(ui, msg, item);
            true
        }
        _ => false,
    }
}

// ── 播放状态（App/GStreamer 快照）────────────────────────────────────────

/// 按消息 id 区分的临时数据 key（识别文本展开状态等）。
fn state_id(key: &str, msg_id: u64) -> egui::Id {
    egui::Id::unique((key, msg_id))
}

/// 语音 / 圆视频进度：只读 App/GStreamer 快照；没有会话时不伪造播放。
fn advance(ctx: &egui::Context, msg_id: u64, _duration: f32) -> (bool, f32) {
    if let Some(real) = super::playback::get(ctx).filter(|state| state.matches(msg_id, msg_id)) {
        if real.playing {
            ctx.request_repaint();
        }
        return (real.playing, real.ratio());
    }
    (false, 0.0)
}

/// 圆视频是否已放大：放大后画面更大、环可见，并且**取消静音**。
fn note_expanded(ctx: &egui::Context, msg_id: u64) -> bool {
    ctx.data(|d| d.get_temp::<bool>(state_id(NOTE_EXPANDED_KEY, msg_id)))
        .unwrap_or(false)
}

fn toggle_note_expanded(ctx: &egui::Context, msg_id: u64) -> bool {
    let expanded = !note_expanded(ctx, msg_id);
    ctx.data_mut(|d| d.insert_temp(state_id(NOTE_EXPANDED_KEY, msg_id), expanded));
    expanded
}

/// 指针相对圆心的角度 → 播放进度（0..=1，12 点起顺时针）。
///
/// `atan2(dx, -dy)`，负数补一圈再除以 2π。
/// 用 `-dy` 是因为屏幕 y 轴向下，而进度环从 12 点开始顺时针。
fn note_ring_ratio(center: egui::Pos2, pos: egui::Pos2) -> f32 {
    let dx = pos.x - center.x;
    let dy = pos.y - center.y;
    let mut angle = dx.atan2(-dy);
    if angle < 0.0 {
        angle += std::f32::consts::TAU;
    }
    (angle / std::f32::consts::TAU).clamp(0.0, 1.0)
}

/// 指针是否落在进度环的命中带里（只有这一圈可拖，圆面中央留给播放键）。
fn note_ring_hit(center: egui::Pos2, pos: egui::Pos2, radius: f32) -> bool {
    let distance = (pos - center).length();
    (distance - radius).abs() <= NOTE_RING_BAND
}

fn note_ring_active(ctx: &egui::Context, msg_id: u64) -> bool {
    ctx.data(|d| d.get_temp::<bool>(state_id(NOTE_RING_ACTIVE_KEY, msg_id)))
        .unwrap_or(false)
}

fn set_note_ring_active(ctx: &egui::Context, msg_id: u64, active: bool) {
    ctx.data_mut(|d| d.insert_temp(state_id(NOTE_RING_ACTIVE_KEY, msg_id), active));
}

fn transcript_id(msg_id: u64) -> egui::Id {
    state_id(TRANSCRIPT_KEY, msg_id)
}

fn transcript_open(ctx: &egui::Context, msg_id: u64) -> bool {
    ctx.data(|d| d.get_temp::<bool>(transcript_id(msg_id)))
        .unwrap_or(false)
}

fn toggle_transcript(ctx: &egui::Context, msg_id: u64) {
    let open = transcript_open(ctx, msg_id);
    ctx.data_mut(|d| d.insert_temp(transcript_id(msg_id), !open));
}

/// 右键菜单用：切换某条消息的识别文本块（已有结果时不再重复请求）。
pub fn toggle_transcript_for(ctx: &egui::Context, message_id: i64) {
    toggle_transcript(ctx, message_id as u64);
}

// ── 识别请求状态（无 ctx）──────────────────────────────────────────────
//
// recognizeSpeech 只回 Ok，结果随 updateMessageContent 推回来；那条路径拿不到
// egui::Context，所以「识别中」与「结果到达后自动展开」只能放在这份无 ctx 状态里，
// 由 draw 每帧读取（与 message/translation.rs 的请求状态同一模式）。加锁范围里不做绘制。
#[derive(Default)]
struct RecognitionState {
    /// 已发请求、结果还没回来的消息：message_id → 发出时刻。
    pending: HashMap<i64, Instant>,
    /// 结果刚到、下一帧要自动展开识别文本块的消息。
    open_on_result: HashSet<i64>,
}

fn recognitions() -> &'static Mutex<Option<RecognitionState>> {
    // HashMap::new() 不是 const，Mutex::new 里只能放 Option，首次用到时再建。
    static STATE: Mutex<Option<RecognitionState>> = Mutex::new(None);
    &STATE
}

fn with_recognitions<R>(f: impl FnOnce(&mut RecognitionState) -> R) -> R {
    let mut guard = recognitions()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    f(guard.get_or_insert_with(RecognitionState::default))
}

/// 发请求前调用：气泡立刻进入「识别中」（不等 TDLib 第一条 content 更新）。
pub fn begin_recognition(message_id: i64) {
    with_recognitions(|state| {
        state.pending.insert(message_id, Instant::now());
        state.open_on_result.remove(&message_id);
    });
}

/// 识别文本到达：结束「识别中」，并请求下一帧展开文本块。
pub fn finish_recognition(message_id: i64) {
    with_recognitions(|state| {
        state.pending.remove(&message_id);
        state.open_on_result.insert(message_id);
    });
}

/// 失败 / 没识别出文字：只结束「识别中」。
pub fn fail_recognition(message_id: i64) {
    with_recognitions(|state| {
        state.pending.remove(&message_id);
        state.open_on_result.remove(&message_id);
    });
}

/// 是否还在等识别结果；超过 RECOGNITION_TIMEOUT 按失败收起（日志留痕，不弹假提示）。
pub fn recognition_pending(message_id: i64) -> bool {
    let now = Instant::now();
    let (pending, timed_out) = with_recognitions(|state| {
        let expired = state
            .pending
            .get(&message_id)
            .is_some_and(|started| now.duration_since(*started) >= RECOGNITION_TIMEOUT);
        if expired {
            state.pending.remove(&message_id);
            (false, true)
        } else {
            (state.pending.contains_key(&message_id), false)
        }
    });
    if timed_out {
        eprintln!(
            "[speech] message {message_id}: 识别结果超过 {}s 没回来，收起识别中",
            RECOGNITION_TIMEOUT.as_secs()
        );
    }
    pending
}

/// 结果到达后的第一帧：取走「请展开」标记（只展开一次）。
fn take_open_on_result(message_id: i64) -> bool {
    with_recognitions(|state| state.open_on_result.remove(&message_id))
}

/// 识别文本块的显示状态：(是否展开, 是否识别中, 文本)。
fn transcript_view_state<'a>(
    ctx: &egui::Context,
    item: &'a VoiceItem,
    msg_id: u64,
) -> (bool, bool, Option<&'a str>) {
    let transcript = item
        .transcript
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let pending = item.transcript_pending || recognition_pending(msg_id as i64);
    // 识别文本刚到的那一帧自动展开一次：右键点完「语音转文字」要直接看到结果。
    if transcript.is_some() && take_open_on_result(msg_id as i64) {
        ctx.data_mut(|data| data.insert_temp(transcript_id(msg_id), true));
    }
    let open = pending || (transcript.is_some() && transcript_open(ctx, msg_id));
    (open, pending, transcript)
}

/// 识别文本块（TranscriptBlock）：有文字画文字，识别中画转圈 + 「识别中…」。
fn draw_transcript_block(
    ui: &mut Ui,
    max_width: f32,
    transcript: Option<&str>,
    pending: bool,
    ctx: &egui::Context,
) {
    ui.add_space(5.0);
    let width = ui.available_width().min(max_width).max(72.0);
    let _ = ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        if let Some(text) = transcript {
            ui.add(
                egui::Label::new(
                    RichText::new(text)
                        .size(TRANSCRIPT_SIZE)
                        .color(theme::text_muted()),
                )
                .wrap(),
            );
        } else if pending {
            ui.horizontal(|ui| {
                crate::ui::components::widgets::spinner(ui, 14.0);
                ui.add(egui::Label::new(
                    RichText::new(crate::i18n::tr_own("识别中…"))
                        .size(TRANSCRIPT_SIZE)
                        .color(theme::text_muted()),
                ));
            });
            ctx.request_repaint();
        }
    });
}

// ── 语音条 ──────────────────────────────────────────────────────────────

/// messageVoiceNote：播放圆钮 + 波形 + 时长 / 未听圆点（+ 转文字按钮与识别文本）。
fn voice_note(ui: &mut Ui, msg: &MessageView, item: &VoiceItem) {
    let ctx = ui.ctx().clone();
    let msg_id = msg.id as u64;
    let duration = item.duration.max(1) as f32;
    let (playing, progress) = advance(&ctx, msg_id, duration);
    let file_state = super::media::download_state(item.file_id, item.local_path.as_deref());

    let wave_w = wave_width(item.duration);
    let bars = wave_bars(item, wave_w);
    let (open, pending, transcript) = transcript_view_state(&ctx, item, msg_id);
    // 有文本或有「识别中」都要占住按钮位，否则卡片宽度会在识别前后跳一下。
    let has_block = transcript.is_some() || pending;
    let transcribe_w = if has_block { GAP + TRANSCRIBE_W } else { 0.0 };
    let card_w = (PLAY_BTN + GAP + wave_w + transcribe_w)
        .min(ui.available_width())
        .max(PLAY_BTN + GAP + 72.0);

    let mut clicked_play = false;
    let mut seek_ratio: Option<f32> = None;
    let mut clicked_transcribe = false;

    let _ = ui.allocate_ui_with_layout(vec2(card_w, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(card_w);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let _ = ui.allocate_ui_with_layout(
            vec2(card_w, 0.0),
            Layout::left_to_right(Align::Min),
            |ui| {
                ui.set_width(card_w);
                ui.spacing_mut().item_spacing = Vec2::ZERO;

                // 左：播放 / 暂停圆钮；右下角角标显示下载 / 失败 / 已完成状态。
                let (btn_rect, btn_resp) =
                    ui.allocate_exact_size(Vec2::splat(PLAY_BTN), Sense::click());
                paint_play_button(ui, btn_rect, playing, &btn_resp);
                let badge_rect = download_badge_rect(btn_rect);
                let badge_resp = ui
                    .interact(
                        badge_rect,
                        ui.scope_id().with(("msg-voice-download", msg_id)),
                        Sense::click(),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                if badge_resp.clicked() {
                    clicked_play = false;
                    use super::media::{emit_action, request, LoadState, MediaActionEvent};
                    match file_state {
                        LoadState::Ready => emit_action(
                            ui.ctx(),
                            MediaActionEvent::OpenFile {
                                message_id: msg_id,
                                file_id: item.file_id,
                            },
                        ),
                        LoadState::Failed => {
                            let _ = request(
                                ui,
                                badge_rect,
                                item.file_id,
                                crate::tdlib::queue::Priority::Normal,
                            );
                            emit_action(
                                ui.ctx(),
                                MediaActionEvent::Retry {
                                    message_id: msg_id,
                                    file_id: item.file_id,
                                },
                            );
                        }
                        LoadState::Idle | LoadState::Unavailable if item.file_id > 0 => {
                            let _ = request(
                                ui,
                                badge_rect,
                                item.file_id,
                                crate::tdlib::queue::Priority::Normal,
                            );
                            emit_action(
                                ui.ctx(),
                                MediaActionEvent::Download {
                                    message_id: msg_id,
                                    file_id: item.file_id,
                                },
                            );
                        }
                        _ => {}
                    }
                }
                paint_download_badge(ui, btn_rect, file_state);
                let btn_resp = btn_resp.on_hover_cursor(CursorIcon::PointingHand);
                if btn_resp.clicked() && !badge_resp.clicked() {
                    clicked_play = true;
                }

                ui.add_space(GAP);

                // 中：波形（点击跳转）+ 时长 / 未听圆点
                let _ = ui.allocate_ui_with_layout(
                    vec2(wave_w, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(wave_w);
                        ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                        let (wave_rect, wave_resp) =
                            ui.allocate_exact_size(vec2(wave_w, WAVE_H), Sense::click());
                        paint_wave(ui, wave_rect, &bars, progress);
                        let wave_resp = wave_resp.on_hover_cursor(CursorIcon::PointingHand);
                        if wave_resp.clicked() {
                            if let Some(pos) = wave_resp.interact_pointer_pos() {
                                let ratio = ((pos.x - wave_rect.left())
                                    / wave_rect.width().max(1.0))
                                .clamp(0.0, 1.0);
                                seek_ratio = Some(ratio);
                            }
                        }
                        // 上边距 2pt
                        ui.add_space(2.0);
                        let _ = ui.allocate_ui_with_layout(
                            vec2(wave_w, 0.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_width(wave_w);
                                ui.spacing_mut().item_spacing.x = DOT_GAP;
                                ui.label(
                                    RichText::new(time_label(item.duration, playing, progress))
                                        .size(12.0)
                                        .color(theme::text_muted()),
                                );
                                if !item.listened {
                                    let (dot, _) =
                                        ui.allocate_exact_size(Vec2::splat(DOT), Sense::hover());
                                    ui.painter().circle_filled(
                                        dot.center(),
                                        DOT * 0.5,
                                        theme::brand(),
                                    );
                                }
                            },
                        );
                    },
                );

                // 右：转文字（24×32 品牌色浅底按钮）
                if has_block {
                    ui.add_space(GAP);
                    let (btn_rect, btn_resp) =
                        ui.allocate_exact_size(vec2(TRANSCRIBE_W, TRANSCRIBE_H), Sense::click());
                    paint_transcribe_button(ui, btn_rect, &btn_resp, open);
                    let btn_resp = btn_resp
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(crate::i18n::tr(
                            "BoostFeatureVoiceToTextConversion",
                            "语音转文字",
                        ));
                    if btn_resp.clicked() {
                        clicked_transcribe = true;
                    }
                }
            },
        );

        // 识别文本 / 识别中（TranscriptBlock）：展开后贴在卡片下方，宽度不超出卡片
        if open {
            draw_transcript_block(ui, card_w.min(TRANSCRIPT_MAX), transcript, pending, &ctx);
        }
    });

    if clicked_play || seek_ratio.is_some() {
        ctx.data_mut(|data| {
            let mut events = data
                .get_temp::<Vec<crate::ui::pages::message::file::AudioUiEvent>>(egui::Id::unique(
                    "tdeeeg-audio-events",
                ))
                .unwrap_or_default();
            if clicked_play {
                events.push(crate::ui::pages::message::file::AudioUiEvent::Toggle {
                    message_id: msg_id,
                });
            }
            if let Some(ratio) = seek_ratio {
                events.push(crate::ui::pages::message::file::AudioUiEvent::Seek {
                    message_id: msg_id,
                    ratio,
                });
            }
            data.insert_temp(egui::Id::unique("tdeeeg-audio-events"), events);
        });
        ctx.request_repaint();
    }
    if clicked_transcribe {
        toggle_transcript(&ctx, msg_id);
    }
}

/// 播放圆钮：品牌色实心圆 + 白色 Lucide Play / Pause（48pt 圆钮内 20pt 图标）
/// 悬停加一圈品牌色柔光、按下缩到 95%。
fn paint_play_button(ui: &Ui, rect: Rect, playing: bool, resp: &egui::Response) {
    let hovered = resp.hovered();
    let pressed = resp.is_pointer_button_down_on();
    let center = rect.center();
    let radius = if pressed {
        rect.width() * 0.5 * 0.95
    } else {
        rect.width() * 0.5
    };
    // 悬停提亮：品牌色往 on_brand（对比色）混一点，不写死白色
    let fill = if hovered {
        theme::blend(theme::brand(), theme::on_brand(), 0.12)
    } else {
        theme::brand()
    };
    let painter = ui.painter();
    if hovered {
        painter.circle_filled(center, radius + 3.0, with_alpha(theme::brand(), 0.16));
    }
    painter.circle_filled(center, radius, fill);
    let icon = if playing { Icon::Pause } else { Icon::Play };
    // Play 图标略向右偏，视觉重心才居中
    let offset = if playing { 0.0 } else { 1.0 };
    let icon_rect = Rect::from_center_size(center + vec2(offset, 0.0), Vec2::splat(20.0));
    icons::paint(ui, icon, icon_rect, theme::on_brand());
}

/// 播放圆钮右下的下载角标（16pt，2pt 描边）。
fn download_badge_rect(btn: Rect) -> Rect {
    let center = egui::pos2(btn.right() - BADGE * 0.25, btn.bottom() - BADGE * 0.25);
    Rect::from_center_size(center, Vec2::splat(BADGE))
}

fn paint_download_badge(ui: &Ui, btn: Rect, state: super::media::LoadState) {
    let rect = download_badge_rect(btn);
    let center = rect.center();
    let painter = ui.painter();
    painter.circle_filled(center, BADGE * 0.5, theme::brand());
    painter.circle_stroke(center, BADGE * 0.5, Stroke::new(2.0, theme::card_bg()));
    let icon = match state {
        super::media::LoadState::Ready => Icon::Check,
        super::media::LoadState::Failed => Icon::RefreshCw,
        _ => Icon::Download,
    };
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(center, Vec2::splat(9.0)),
        theme::on_brand(),
    );
}

/// 波形竖条：已播部分 100% 品牌色，未播部分 40% 透明度。
fn paint_wave(ui: &Ui, rect: Rect, bars: &[u8], progress: f32) {
    let painter = ui.painter();
    let count = bars.len().max(1) as f32;
    let played_color = theme::brand();
    let pending_color = with_alpha(theme::brand(), 0.4);
    for (index, value) in bars.iter().enumerate() {
        let height = bar_height(*value);
        let x = rect.left() + index as f32 * (BAR_W + BAR_GAP);
        let played = (index as f32 / count) < progress;
        let bar = Rect::from_min_size(
            egui::pos2(x, rect.center().y - height * 0.5),
            Vec2::new(BAR_W, height),
        );
        painter.rect_filled(
            bar,
            egui::CornerRadius::same(1),
            if played { played_color } else { pending_color },
        );
    }
}

/// 转文字按钮：品牌色 15% 浅底 + 品牌色图标（悬停 25%）。
fn paint_transcribe_button(ui: &Ui, rect: Rect, resp: &egui::Response, open: bool) {
    let alpha = if resp.hovered() { 0.25 } else { 0.15 };
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        egui::CornerRadius::same(6),
        with_alpha(theme::brand(), alpha),
    );
    // 展开后换成向上箭头，否则用「文字」语义的图标
    let icon = if open { Icon::ArrowUp } else { Icon::FileText };
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(15.0)),
        theme::brand(),
    );
}

// ── 圆视频 ──────────────────────────────────────────────────────────────

/// messageVideoNote：128pt 圆形画面 + 中央播放键 + 左下时长胶囊 + 右下观看数 / 时间胶囊。
///
/// 画面 的 video(muted loop)：**就地**在圆里播
/// 不再点开全屏查看器。画面来源只有一条——App 的圆视频会话
/// （super::video_note::Link 快照）：
/// - 有帧：按内切圆采样把这一帧画进圆盘；
/// - 会话已建但还没出帧：先铺 video_note.thumbnail 封面（没下完时是 minithumbnail），
///   再叠转圈指示，点击仍有反馈；
/// - 没有会话：封面 + 黑色半透明播放键（未播放态），点击建会话。
///
/// 每帧画到这条消息就向 App 报备一次可见性，滚出视口后会话会被回收。
fn video_note(ui: &mut Ui, msg: &MessageView, item: &VoiceItem) {
    let ctx = ui.ctx().clone();
    let msg_id = msg.id as u64;
    let file_state = super::media::download_state(item.file_id, item.local_path.as_deref());
    super::video_note::mark_visible(&ctx, msg_id);

    let link = super::video_note::get(&ctx, msg_id);
    let playing = link.as_ref().map(|link| link.playing).unwrap_or(false);
    let progress = link.as_ref().map(|link| link.ratio()).unwrap_or(0.0);
    let has_frame = link.as_ref().is_some_and(|link| link.frame.is_some());
    if playing {
        ctx.request_repaint();
    }

    // 放大态：直径 128 → 280。放大后取消静音，所以尺寸
    // 必须在分配矩形之前定下来，气泡内边距与后续所有叠层都按它排版。
    let expanded = note_expanded(&ctx, msg_id);
    let size = if expanded {
        VIDEO_NOTE_EXPANDED
    } else {
        VIDEO_NOTE
    };
    // 一个交互区同时承担「点画面播放 / 暂停」和「拖环跳转」：分成两个 widget 会互相
    // 抢命中（后注册的盖住先注册的，放大后点圆心就暂停不了）。按下位置是否在环上，
    // 在手势开始时判定一次，之后整段手势都归它。
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
    let hovered = resp.hovered();

    paint_note_disc(ui, rect, hovered);

    // 1) 会话里的实时帧 → 2) 封面（按 100% 圆角烘焙的贴图）→ 3) 视频图标占位。
    let mut painted = false;
    if let Some(frame) = link.as_ref().and_then(|link| link.frame.as_ref()) {
        super::video_note::paint_frame(ui.painter(), rect, frame);
        painted = true;
    }
    if !painted {
        let preview = super::media::paint(
            ui,
            rect,
            item.file_id,
            None,
            item.thumb.as_ref(),
            CornerRadius::same(100),
            false,
            crate::tdlib::queue::Priority::High,
        );
        painted = preview.painted;
    }
    if !painted {
        icons::paint(
            ui,
            Icon::Video,
            Rect::from_center_size(rect.center(), Vec2::splat(24.0)),
            theme::text_muted(),
        );
    }

    // 会话已建立但还没出帧：缓冲指示（不能让人对着静止封面点了没反应）。
    if link.is_some() && !has_frame {
        let spinner = Rect::from_center_size(rect.center(), Vec2::splat(32.0));
        crate::ui::components::widgets::spinner_at(ui, spinner);
        ctx.request_repaint();
    }

    // 播放中：贴着画面内沿的进度环。只在放大后显示环（`v-if="!transcriptOpen && noteExpanded"`）
    // 128pt 的小圆上画环会压住画面。
    let mut ring_seek: Option<f32> = None;
    // 环只在放大且有会话时可拖。
    let ring_ready = expanded && link.is_some();
    let ring_radius = rect.width() * 0.5 - NOTE_RING_INSET;
    let hover_ring = ring_ready
        && resp
            .hover_pos()
            .is_some_and(|pos| note_ring_hit(rect.center(), pos, ring_radius));
    // 手势起点在环上 → 这次按下 / 拖动整段都算拖环（对应 的 pointerdown 命）。
    // 用「按下点」判定，而不是 `drag_started` 当帧的指针位置：egui 把一次拖动里的多个
    // pointer-move 合帧投递，等 `dragged()` 变真时指针早已离开环带，按当帧位置判定
    // 会永远命中不了（试过，环上拖动会被判成「点画面」）。
    // `press_origin` 在整个按下期间保持不变，正好对应pointerdown 命中。
    let press_on_ring = ring_ready
        && ui.input(|input| {
            input
                .pointer
                .press_origin()
                .is_some_and(|pos| note_ring_hit(rect.center(), pos, ring_radius))
        });
    // 本次手势是否算「拖环」：按下点在环上，并且这一帧确实在拖 / 刚松手。
    // 注意不能用 `interact_pointer_pos()` 取松手位置——指针一松开它就变 None，
    // 而 egui-mcp / 快速拖动常常整段手势都在同一帧内完成（按下→移动→松手）。
    let dragging = press_on_ring && (resp.drag_started() || resp.dragged() || resp.drag_stopped());
    if press_on_ring && resp.dragged() {
        set_note_ring_active(&ctx, msg_id, true);
    }
    if resp.drag_stopped() && !press_on_ring {
        set_note_ring_active(&ctx, msg_id, false);
    }
    let ring_active = dragging || (ring_ready && note_ring_active(&ctx, msg_id));
    // 指针位置：拖动中取最新位置（不要求仍按着）。
    let pointer = ui.input(|input| input.pointer.latest_pos());
    // 只有「真的在拖」才 seek（在 pointerdown / pointermove 时调用）。
    // 悬停绝不能 seek：指针停在环上时每帧都会把播放位置钉回指针角度，视频等于卡死
    // （实际：hover 到 6 点后 pos 永远是 3000，再也播不动）。悬停只改样式与光标。
    if dragging && ring_ready {
        if let Some(pos) = pointer {
            ring_seek = Some(note_ring_ratio(rect.center(), pos));
        }
    }
    if ring_ready && (playing || dragging || hover_ring || ring_active) {
        // 拖动中画「拖到哪」，不是播放器的旧进度，否则端点会跳回去。
        paint_note_ring(
            ui,
            rect,
            ring_seek.unwrap_or(progress),
            hover_ring || ring_active,
            ring_active,
        );
    }
    if hover_ring || dragging {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if !playing && ring_seek.is_none() {
        // 未播放：中央黑色半透明 Play 钮（40pt，黑 50%）
        let center = rect.center();
        ui.painter().circle_filled(center, 20.0, note_mask());
        icons::paint(
            ui,
            Icon::Play,
            Rect::from_center_size(center + vec2(1.0, 0.0), Vec2::splat(20.0)),
            theme::on_brand(),
        );
    }

    // 左下：播放器真实时长优先，没到才按 TDLib 整数秒。
    let label = note_time_label(link.as_ref(), playing, item.duration, progress);
    paint_duration_pill(ui, rect, label, !item.listened);
    // 右下：观看数 + 发送时间
    paint_meta_pill(ui, msg, rect);

    // 未观看：右上品牌色小圆点（is_viewed 蓝点）
    if !item.listened {
        let dot = egui::pos2(rect.center().x + size * 0.30, rect.center().y - size * 0.30);
        ui.painter().circle_filled(dot, 4.0, theme::brand());
        ui.painter()
            .circle_stroke(dot, 4.0, Stroke::new(1.5, theme::card_bg()));
    }

    if file_state == super::media::LoadState::Failed {
        let badge = Rect::from_center_size(
            egui::pos2(rect.left() + 14.0, rect.top() + 14.0),
            Vec2::splat(18.0),
        );
        ui.painter().circle_filled(badge.center(), 9.0, note_mask());
        icons::paint(ui, Icon::AlertTriangle, badge, theme::on_brand());
    }

    // 环形拖动：每帧把指针位置交给 App（它对 GStreamer seek 做节流，并保证
    // 松手那一帧的位置一定会落地）。拖动期间不再往下画叠层，避免和拖动抢交互。
    if let Some(ratio) = ring_seek {
        super::media::emit_action(
            &ctx,
            super::media::MediaActionEvent::NoteSeek {
                message_id: msg_id,
                ratio,
            },
        );
        ctx.request_repaint();
        if note_ring_active(&ctx, msg_id) {
            return;
        }
    }

    // 右上角：展开 / 收起（24pt 圆钮，黑 50%）。
    // 放大后才出声，所以这个按钮同时决定音量（见点击处发的 `muted`）。
    let expand_rect = Rect::from_center_size(
        egui::pos2(
            rect.center().x + size * 0.5 - 14.0,
            rect.center().y - size * 0.5 + 14.0,
        ),
        Vec2::splat(NOTE_EXPAND_BTN),
    );
    let expand_resp = ui
        .interact(
            expand_rect,
            ui.scope_id().with(("msg-video-note-expand", msg_id)),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    ui.painter().circle_filled(
        expand_rect.center(),
        NOTE_EXPAND_BTN * 0.5,
        Color32::from_rgba_unmultiplied(0, 0, 0, if expand_resp.hovered() { 180 } else { 128 }),
    );
    icons::paint(
        ui,
        if expanded {
            Icon::Minimize
        } else {
            Icon::Maximize
        },
        Rect::from_center_size(expand_rect.center(), Vec2::splat(14.0)),
        theme::on_brand(),
    );
    if expand_resp.clicked() {
        let now_expanded = toggle_note_expanded(&ctx, msg_id);
        super::media::emit_action(
            &ctx,
            super::media::MediaActionEvent::NoteMuted {
                message_id: msg_id,
                muted: !now_expanded,
            },
        );
        ctx.request_repaint();
        return;
    }

    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    // 点击环 = 跳到点击位置；点圆心才是播放 / 暂停。
    if resp.clicked() {
        let on_ring = ring_ready
            && resp
                .interact_pointer_pos()
                .is_some_and(|pos| note_ring_hit(rect.center(), pos, ring_radius));
        if on_ring {
            if let Some(pos) = resp.interact_pointer_pos() {
                super::media::emit_action(
                    &ctx,
                    super::media::MediaActionEvent::NoteSeek {
                        message_id: msg_id,
                        ratio: note_ring_ratio(rect.center(), pos),
                    },
                );
                ctx.request_repaint();
                return;
            }
        }
        use super::media::{emit_action, request, LoadState, MediaActionEvent};
        if file_state == LoadState::Failed {
            // 下载失败：先重排一次下载，再让 App 记一次重试（有可见反馈）。
            let _ = request(ui, rect, item.file_id, crate::tdlib::queue::Priority::High);
            emit_action(
                &ctx,
                MediaActionEvent::Retry {
                    message_id: msg_id,
                    file_id: item.file_id,
                },
            );
        } else {
            // 没有本地文件也能播：App 会建 TDLib Range 流式会话。
            // 静音跟随放大态：只有放大后的圆盘才出声。
            emit_action(
                &ctx,
                MediaActionEvent::PlayNote {
                    message_id: msg_id,
                    file_id: item.file_id,
                    muted: !expanded,
                },
            );
        }
        ctx.request_repaint();
    }
}

/// 圆视频左下角时长：播放中优先用播放器真实时长算剩余（effectiveDuration：
/// video 元数据优先、没到才退回 TDLib 整数秒），未播放 / 暂停显示总时长。
fn note_time_label(
    link: Option<&super::video_note::Link>,
    playing: bool,
    duration: i32,
    progress: f32,
) -> String {
    match link.filter(|link| link.duration_ms > 0) {
        Some(link) if playing => duration_text((link.remaining_ms() / 1000) as i32),
        _ => time_label(duration, playing, progress),
    }
}

/// 圆视频圆形底：同心圆做径向渐变（外圈淡、内圈稍浓），比纯色更像「画面占位」。
fn paint_note_disc(ui: &Ui, rect: Rect, hovered: bool) {
    let center = rect.center();
    let radius = rect.width() * 0.5;
    let outer = theme::blend(
        theme::card_bg(),
        theme::brand(),
        if hovered { 0.16 } else { 0.12 },
    );
    let inner = theme::blend(
        theme::card_bg(),
        theme::brand(),
        if hovered { 0.34 } else { 0.28 },
    );
    const RINGS: usize = 28;
    let painter = ui.painter();
    for index in 0..RINGS {
        let t = index as f32 / (RINGS - 1) as f32;
        // 从外到内逐圈收小，颜色由外圈淡色过渡到内圈浓色
        let ring_radius = (radius * (1.0 - t * 0.985)).max(1.0);
        painter.circle_filled(center, ring_radius, theme::blend(outer, inner, t));
    }
    painter.circle_stroke(center, radius - 0.5, Stroke::new(1.0, theme::divider()));
}

/// 圆视频播放进度环（SVG 进度环：轨道 35% 白 + 已播实线 + 拖拽端点）。
///
/// interacting = 悬停在环上或正在拖：轨道 1→1.5、
/// 已播 1.5→2，并画出端点圆钮（半径 active ? 3.5: 2.75）。
fn paint_note_ring(ui: &Ui, rect: Rect, progress: f32, interacting: bool, active: bool) {
    let center = rect.center();
    let radius = rect.width() * 0.5 - NOTE_RING_INSET;
    let painter = ui.painter();
    let track_width = if interacting { 1.5 } else { 1.0 };
    let played_width = if interacting { 2.0 } else { 1.5 };
    painter.circle_stroke(
        center,
        radius,
        Stroke::new(track_width, with_alpha(theme::on_brand(), 0.35)),
    );
    if progress > 0.0 {
        // 12 点方向顺时针画弧（rotate(-90) + dashoffset）
        let steps = ((progress * 96.0).ceil() as usize).max(2);
        let mut points: Vec<egui::Pos2> = Vec::with_capacity(steps + 1);
        for index in 0..=steps {
            let angle = -std::f32::consts::FRAC_PI_2
                + std::f32::consts::TAU * progress * (index as f32 / steps as f32);
            points.push(center + vec2(angle.cos(), angle.sin()) * radius);
        }
        painter.add(egui::Shape::line(
            points,
            Stroke::new(played_width, theme::on_brand()),
        ));
    }
    // 端点只在交互时出现，静止时不遮挡画面。
    if interacting {
        let angle = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * progress;
        let knob = center + vec2(angle.cos(), angle.sin()) * radius;
        painter.circle_filled(knob, if active { 3.5 } else { 2.75 }, theme::on_brand());
    }
}

/// 左下时长胶囊（黑 50% 圆角胶囊）。
fn paint_duration_pill(ui: &Ui, circle: Rect, label: String, unread: bool) {
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(label, FontId::proportional(11.0), theme::on_brand());
    let dot_w = if unread { DOT_GAP + DOT } else { 0.0 };
    let size = vec2(
        galley.size().x + 16.0 + dot_w,
        galley.size().y.max(12.0) + 4.0,
    );
    let rect = Rect::from_min_size(
        egui::pos2(circle.left() + 4.0, circle.bottom() - size.y - 4.0),
        size,
    );
    painter.rect_filled(rect, egui::CornerRadius::same(255), note_mask());
    let text_pos = egui::pos2(rect.left() + 8.0, rect.center().y - galley.size().y * 0.5);
    painter.galley(text_pos, galley.clone(), theme::on_brand());
    if unread {
        painter.circle_filled(
            egui::pos2(
                text_pos.x + galley.size().x + DOT_GAP + DOT * 0.5,
                rect.center().y,
            ),
            DOT * 0.5,
            theme::on_brand(),
        );
    }
}

/// 右下胶囊：观看数（Eye 图标 + 数字，0 时不显示）+ 发送时间 HH:mm（胶囊）。
fn paint_meta_pill(ui: &Ui, msg: &MessageView, circle: Rect) {
    let time = clock_text(msg.date);
    let views = msg.views.max(0);
    let has_eye = views > 0;
    if time.is_empty() && !has_eye {
        return;
    }
    let painter = ui.painter();
    let time_galley = if time.is_empty() {
        None
    } else {
        Some(painter.layout_no_wrap(time, FontId::proportional(11.0), theme::on_brand()))
    };
    let count_galley = if has_eye {
        Some(painter.layout_no_wrap(
            views.to_string(),
            FontId::proportional(11.0),
            theme::on_brand(),
        ))
    } else {
        None
    };
    let eye_w = if has_eye { 12.0 } else { 0.0 };
    let time_w = time_galley.as_ref().map_or(0.0, |g| g.size().x);
    let count_w = count_galley.as_ref().map_or(0.0, |g| g.size().x);
    let gap_eye = if eye_w > 0.0 && (count_w > 0.0 || time_w > 0.0) {
        3.0
    } else {
        0.0
    };
    let gap_count = if count_w > 0.0 && time_w > 0.0 {
        4.0
    } else {
        0.0
    };
    let content_w = eye_w + gap_eye + count_w + gap_count + time_w;
    let size = vec2(content_w + 16.0, 12.0 + 4.0);
    let rect = Rect::from_min_size(
        egui::pos2(
            circle.right() - size.x - 4.0,
            circle.bottom() - size.y - 4.0,
        ),
        size,
    );
    painter.rect_filled(rect, egui::CornerRadius::same(255), note_mask());
    let mut x = rect.left() + 8.0;
    let center_y = rect.center().y;
    if has_eye {
        icons::paint(
            ui,
            Icon::Eye,
            Rect::from_center_size(egui::pos2(x + 6.0, center_y), Vec2::splat(12.0)),
            theme::on_brand(),
        );
        x += eye_w + gap_eye;
    }
    if let Some(galley) = count_galley {
        let width = galley.size().x;
        painter.galley(
            egui::pos2(x, center_y - galley.size().y * 0.5),
            galley,
            theme::on_brand(),
        );
        x += width + gap_count;
    }
    if let Some(galley) = time_galley {
        painter.galley(
            egui::pos2(x, center_y - galley.size().y * 0.5),
            galley,
            theme::on_brand(),
        );
    }
}

// ── 尺寸 / 文本辅助 ────────────────────────────────────────────────────

/// 波形宽度：ProgressVoice 一致（时长 2s → 72pt、30s → 226pt 线性插值）。
fn wave_width(duration: i32) -> f32 {
    let seconds = (duration as f32).clamp(2.0, 30.0);
    (72.0 + (226.0 - 72.0) * (seconds - 2.0) / 28.0).round()
}

/// 竖条数量：每根 2pt + 2pt 间距，共 4n-2pt，取整保证不超出波形宽度（一致）。
fn wave_bar_count(wave_w: f32) -> usize {
    (((wave_w + 2.0) / (BAR_W + BAR_GAP)).floor() as usize).max(1)
}

/// 波形采样（0..31）：按竖条数量重采样；没有波形数据时全部画最短条（兜底）。
fn wave_bars(item: &VoiceItem, wave_w: f32) -> Vec<u8> {
    let count = wave_bar_count(wave_w);
    if item.waveform.is_empty() {
        return vec![0; count];
    }
    let samples = &item.waveform;
    (0..count)
        .map(|index| {
            let sample = (index * samples.len()) / count;
            samples[sample.min(samples.len() - 1)].min(31)
        })
        .collect()
}

/// 采样值 → 竖条高度（Math.max(3, Math.round(v / 31 * 18))）。
fn bar_height(value: u8) -> f32 {
    (BAR_MAX * (value.min(31) as f32 / 31.0))
        .round()
        .max(BAR_MIN)
}

/// 时长标签：播放中显示剩余时长，未播放 / 暂停显示总时长。
fn time_label(duration: i32, playing: bool, progress: f32) -> String {
    if playing {
        let total = duration.max(0) as f32;
        duration_text((total * (1.0 - progress.clamp(0.0, 1.0))).floor() as i32)
    } else {
        duration_text(duration)
    }
}

/// 主题色的半透明变体（波形未播段、柔光、浅底按钮等）。
fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    let a = (a as f32 * alpha.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// 覆盖在画面 / 圆钮上的黑色半透明遮罩（黑 50%）。
///
/// 这是「内容画面自身的遮罩色」：纯黑 50%，不属于主题语义色，
/// 所以按内容色用局部常量处理（与 media.rs 的 tag_bg 同理）。
fn note_mask() -> Color32 {
    Color32::from_rgba_unmultiplied(0, 0, 0, 128)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headless_input() -> egui::RawInput {
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(600.0, 400.0),
        ));
        input
    }

    /// 识别中要真的画出「识别中…」块（不是一条空行）。
    #[test]
    fn pending_transcript_block_occupies_height() {
        let ctx = egui::Context::default();
        let input = headless_input();
        let height = |item: VoiceItem, id: i64| {
            let msg = MessageView {
                id,
                content: MessageContent::Voice(item),
                ..MessageView::default()
            };
            let mut size = egui::Vec2::ZERO;
            let mut output = ctx.run_ui(input.clone(), |ui| {
                ui.set_max_width(460.0);
                size = ui
                    .scope(|ui| {
                        if let MessageContent::Voice(item) = &msg.content {
                            voice_note(ui, &msg, item);
                        }
                    })
                    .response
                    .rect
                    .size();
            });
            output.textures_delta.clear();
            size.y
        };
        let idle = height(
            VoiceItem {
                duration: 8,
                ..VoiceItem::default()
            },
            9_200_002,
        );
        let pending = height(
            VoiceItem {
                duration: 8,
                transcript_pending: true,
                ..VoiceItem::default()
            },
            9_200_003,
        );
        assert!(
            pending > idle + 8.0,
            "识别中块没画出来：idle={idle} pending={pending}"
        );
    }

    /// 识别完成：自动展开一次，展开状态留在 ctx 里（后续帧仍然显示）。
    #[test]
    fn finished_transcript_auto_opens_and_stays() {
        let ctx = egui::Context::default();
        let input = headless_input();
        let message_id = 9_200_004;
        let item = VoiceItem {
            duration: 8,
            transcript: Some("识别出来的文字".to_string()),
            ..VoiceItem::default()
        };
        let msg = MessageView {
            id: message_id,
            content: MessageContent::Voice(item.clone()),
            ..MessageView::default()
        };
        let draw = |ctx: &egui::Context| {
            let mut size = egui::Vec2::ZERO;
            let mut output = ctx.run_ui(input.clone(), |ui| {
                ui.set_max_width(460.0);
                size = ui
                    .scope(|ui| voice_note(ui, &msg, &item))
                    .response
                    .rect
                    .size();
            });
            output.textures_delta.clear();
            size.y
        };
        let collapsed = draw(&ctx);
        finish_recognition(message_id);
        let opened = draw(&ctx);
        assert!(
            opened > collapsed + 8.0,
            "识别结果没自动展开：collapsed={collapsed} opened={opened}"
        );
        let again = draw(&ctx);
        assert!((again - opened).abs() < 1.0, "展开状态要留在 ctx 里");
    }

    /// 识别请求的三段落点：发请求 → 识别中；拿到文本 → 收起并请求展开；失败 → 只收起。
    #[test]
    fn recognition_request_settles_on_text_and_error() {
        let message_id = 9_200_001;
        begin_recognition(message_id);
        assert!(recognition_pending(message_id), "发请求后要立刻显示识别中");
        finish_recognition(message_id);
        assert!(!recognition_pending(message_id));
        assert!(
            take_open_on_result(message_id),
            "识别完成要让文本块自动展开"
        );
        assert!(!take_open_on_result(message_id), "只自动展开一次");

        begin_recognition(message_id);
        fail_recognition(message_id);
        assert!(!recognition_pending(message_id));
        assert!(!take_open_on_result(message_id), "失败不展开");
        // 别的消息不受影响（状态按消息 id 隔离，不按会话）。
        assert!(!recognition_pending(message_id + 1));
    }

    #[test]
    fn wave_width_matches_web_curve() {
        // 2s → 72pt，30s → 226pt，两端 clamp
        assert_eq!(wave_width(2), 72.0);
        assert_eq!(wave_width(30), 226.0);
        assert_eq!(wave_width(0), 72.0);
        assert_eq!(wave_width(120), 226.0);
        let mid = wave_width(12);
        assert!(mid > 100.0 && mid < 160.0, "12s 波形宽度异常: {mid}");
    }

    #[test]
    fn wave_bar_count_fills_width() {
        for duration in [0, 2, 7, 12, 30, 99] {
            let width = wave_width(duration);
            let count = wave_bar_count(width);
            let used = count as f32 * BAR_W + count.saturating_sub(1) as f32 * BAR_GAP;
            assert!(
                used <= width + 2.0,
                "duration={duration} used={used} width={width}"
            );
            assert!(
                used > width - 4.0,
                "duration={duration} used={used} width={width}"
            );
        }
    }

    #[test]
    fn wave_bars_resample_and_keep_short_bar_fallback() {
        let item = VoiceItem {
            duration: 12,
            waveform: (0u8..31).collect(),
            ..VoiceItem::default()
        };
        let width = wave_width(item.duration);
        let bars = wave_bars(&item, width);
        assert_eq!(bars.len(), wave_bar_count(width));
        assert!(bars.iter().all(|value| *value <= 31));
        assert!(bars.iter().any(|value| *value > 20));

        // 没有波形：全部最短条（兜底）
        let empty = VoiceItem {
            duration: 6,
            ..VoiceItem::default()
        };
        let bars = wave_bars(&empty, wave_width(empty.duration));
        assert!(!bars.is_empty());
        assert!(bars.iter().all(|value| bar_height(*value) == BAR_MIN));
    }

    #[test]
    fn time_label_shows_remaining_only_while_playing() {
        assert_eq!(time_label(12, false, 0.5), "0:12");
        assert_eq!(time_label(12, true, 0.5), "0:06");
        assert_eq!(time_label(12, true, 1.0), "0:00");
        assert_eq!(time_label(75, true, 0.0), "1:15");
    }

    #[test]
    fn played_prefix_uses_full_opacity() {
        // 进度 50% 时前一半竖条不透明、后一半 40%
        let progress = 0.5;
        let count = 10.0;
        let played: Vec<bool> = (0..10).map(|i| (i as f32 / count) < progress).collect();
        assert!(played[..5].iter().all(|p| *p));
        assert!(played[5..].iter().all(|p| !p));
    }

    #[test]
    fn note_time_label_prefers_player_duration_while_playing() {
        let link = crate::ui::pages::message::video_note::Link {
            message_id: 1,
            playing: true,
            position_ms: 3_000,
            duration_ms: 12_000,
            frame: None,
        };
        // 播放中：用播放器真实时长算剩余（12s - 3s = 9s），不是 TDLib 的整数秒。
        assert_eq!(note_time_label(Some(&link), true, 7, 0.25), "0:09");
        // 未播放：显示总时长，且退回 TDLib 秒数（播放器可能还没给 duration）。
        assert_eq!(note_time_label(Some(&link), false, 7, 0.25), "0:07");
        // 没有会话 / 时长未知：进度取自快照比例，不会伪造成 0:00。
        assert_eq!(note_time_label(None, true, 12, 0.5), "0:06");
    }

    /// 圆视频行必须真的画出圆形画面（不是空行）：空行是「消息区里一条 128pt 的空白」，
    /// 肉眼看起来就是消息丢了。这里用无窗口上下文画一遍，断言画出了圆内顶点。
    #[test]
    fn video_note_row_paints_a_disc() {
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(600.0, 400.0),
        ));
        let item = VoiceItem {
            video_note: true,
            duration: 7,
            ..VoiceItem::default()
        };
        let msg = MessageView {
            id: 248,
            sender: "阿泽".to_owned(),
            content: MessageContent::Voice(item.clone()),
            ..MessageView::default()
        };
        let mut sized = egui::Vec2::ZERO;
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_max_width(460.0);
            sized = ui
                .scope(|ui| {
                    video_note(ui, &msg, &item);
                })
                .response
                .rect
                .size();
        });
        output.textures_delta.clear();
        assert!(
            sized.x >= VIDEO_NOTE - 1.0 && sized.y >= VIDEO_NOTE - 1.0,
            "圆视频占位尺寸异常：{:?}",
            sized
        );
    }

    /// 展开态按消息隔离、可来回切；它同时决定圆盘直径与是否静音。
    #[test]
    fn note_expanded_toggles_per_message() {
        let ctx = egui::Context::default();
        assert!(!note_expanded(&ctx, 248), "默认不放大");
        assert!(toggle_note_expanded(&ctx, 248));
        assert!(note_expanded(&ctx, 248));
        assert!(!note_expanded(&ctx, 249), "别的消息不受影响");
        assert!(!toggle_note_expanded(&ctx, 248), "再点一次收起");
        assert!(!note_expanded(&ctx, 248));
        // 放大态 → 出声：静音标志就是「未放大」。
        assert!(toggle_note_expanded(&ctx, 248));
        assert!(note_expanded(&ctx, 248));
    }

    /// 环形拖动角度换算：12 点 = 0、3 点 = 0.25、6 点 = 0.5、9 点 = 0.75（顺时针）。
    /// 角度用 atan2(dx, -dy) 计算，屏幕 y 轴向下不影响结果。
    #[test]
    fn ring_ratio_matches_web_atan2() {
        let center = egui::pos2(100.0, 100.0);
        let at = |dx: f32, dy: f32| note_ring_ratio(center, center + vec2(dx, dy));
        assert!((at(0.0, -50.0) - 0.0).abs() < 1e-4, "12 点应为 0");
        assert!((at(50.0, 0.0) - 0.25).abs() < 1e-4, "3 点应为 0.25");
        assert!((at(0.0, 50.0) - 0.5).abs() < 1e-4, "6 点应为 0.5");
        assert!((at(-50.0, 0.0) - 0.75).abs() < 1e-4, "9 点应为 0.75");
        // 越过 12 点要绕回起点附近，不是负值。
        let just_before = at(-6.0, -50.0);
        assert!(
            just_before > 0.95 && just_before <= 1.0,
            "11 点半应在 1.0 附近"
        );
        // 圆心（dx = dy = 0）角度本来无定义：Rust 与 JS 的 atan2(0, -0.0) 都返回 π，
        // 即 0.5。实际拖不到这里——命中带只有环那一圈（见下方命中测试）。
        assert!((at(0.0, 0.0) - 0.5).abs() < 1e-4);
    }

    /// 命中带只有环那一圈：圆心（播放键）与圆外都不算命中，否则点播放会变成拖进度。
    #[test]
    fn ring_hit_only_matches_the_track_band() {
        let center = egui::pos2(100.0, 100.0);
        let radius = 60.0;
        assert!(
            note_ring_hit(center, egui::pos2(160.0, 100.0), radius),
            "环上应命中"
        );
        assert!(
            note_ring_hit(
                center,
                egui::pos2(160.0 + NOTE_RING_BAND - 0.5, 100.0),
                radius
            ),
            "环外半个命中带仍算命中"
        );
        assert!(
            !note_ring_hit(center, center, radius),
            "圆心必须点穿到播放键"
        );
        assert!(
            !note_ring_hit(center, egui::pos2(100.0 + radius * 0.5, 100.0), radius),
            "圆面中部不该命中"
        );
        assert!(
            !note_ring_hit(
                center,
                egui::pos2(100.0 + radius + NOTE_RING_BAND + 2.0, 100.0),
                radius
            ),
            "环外更远不命中"
        );
    }

    #[test]
    fn note_diameter_follows_expanded_state() {
        // noteSize：默认 128，展开 280；两者都要能放进气泡上限（460）。
        assert!(VIDEO_NOTE < VIDEO_NOTE_EXPANDED);
        assert!(VIDEO_NOTE_EXPANDED <= crate::ui::pages::message::BUBBLE_MAX);
    }

    #[test]
    fn advance_uses_only_real_playback_snapshot() {
        let ctx = egui::Context::default();
        crate::ui::pages::message::playback::set(&ctx, None);
        assert_eq!(advance(&ctx, 9, 12.0), (false, 0.0));
        crate::ui::pages::message::playback::set(
            &ctx,
            Some(crate::ui::pages::message::playback::Snapshot {
                message_id: 9,
                playing: true,
                position_ms: 3_000,
                duration_ms: 12_000,
            }),
        );
        assert_eq!(advance(&ctx, 9, 12.0), (true, 0.25));
    }
}
