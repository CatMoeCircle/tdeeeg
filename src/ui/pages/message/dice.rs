//! 骰子动画：普通骰子单张 TGS；老虎机 的「静态背景 + 合并卷轴 + 拉杆」
//! 自下而上合成。每条消息独立保存播放进度，结果只播放一次。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, ColorImage, Rect, TextureHandle, TextureOptions, Ui};
use lottie_player::{merge_reels, AnimCache, AnimSource, GlobalLimits, Player};

use crate::store::message::{DiceItem, DiceSlotMachine, DiceState, StickerItem};

use super::media::resolve_local;

thread_local! {
    pub static DICE_RUNTIME: std::cell::RefCell<DiceRuntime> = std::cell::RefCell::new(DiceRuntime::new());
}

const FRAME_BUDGET: usize = 32 * 1024 * 1024;
const MAX_PLAYERS: usize = 24;
const MAX_PLAYED: usize = 512;

#[derive(Clone, PartialEq, Eq, Hash)]
struct StateKey(Vec<(i32, PathBuf)>);

struct Parts {
    reels: Player,
    background: Option<Arc<AnimSource>>,
    lever: Option<Player>,
    texture: Option<TextureHandle>,
    resolution: u32,
}

impl Parts {
    fn frame_count(&self) -> u32 {
        self.reels.frame_count()
    }
}

struct Playback {
    /// 初态只在结果到达前需要；终态已经就绪的历史骰子直接停在结果末帧，不解析初态。
    initial: Option<Parts>,
    final_state: Option<Parts>,
    initial_key: StateKey,
    final_key: StateKey,
    looping: bool,
    unread: bool,
    success_emitted: bool,
    confetti_allowed: bool,
    confetti_started: Option<f64>,
    play_result: bool,
}

pub struct DiceRuntime {
    cache: Arc<Mutex<AnimCache>>,
    entries: HashMap<u64, Playback>,
    order: Vec<u64>,
    /// 解析失败的状态，避免每帧重复读盘 / 打印日志。文件内容变了（key 变）才重试。
    failed: HashSet<StateKey>,
    /// 已经播放过结果的骰子：运行时条目被 LRU 淘汰后重新创建时不再重播。
    played: HashSet<u64>,
    played_order: Vec<u64>,
}

impl DiceRuntime {
    pub fn new() -> Self {
        Self {
            cache: Arc::new(Mutex::new(AnimCache::new(
                GlobalLimits {
                    max_fps: 60,
                    max_size: 512,
                },
                FRAME_BUDGET,
            ))),
            entries: HashMap::new(),
            order: Vec::new(),
            failed: HashSet::new(),
            played: HashSet::new(),
            played_order: Vec::new(),
        }
    }

    /// 成功绘制返回 true；文件未完整落盘返回 false，由调用方显示占位并排队下载。
    pub fn paint(
        &mut self,
        ui: &mut Ui,
        message_id: u64,
        rect: Rect,
        item: &DiceItem,
        unread: bool,
        outgoing: bool,
    ) -> bool {
        if !ui.is_rect_visible(rect) {
            self.pause(message_id);
            return false;
        }

        let initial_key = StateKey(state_paths(&item.initial_state));
        let final_key = StateKey(if item.value > 0 && item.final_state.is_some() {
            state_paths(&item.final_state)
        } else {
            Vec::new()
        });
        let initial_ready = paths_ready(&initial_key.0);
        let final_ready = paths_ready(&final_key.0);
        if !initial_ready && !final_ready {
            return false;
        }

        let rebuild = self
            .entries
            .get(&message_id)
            .is_none_or(|entry| entry.initial_key != initial_key);
        let mut remember_played = false;
        if rebuild {
            let final_state = if final_ready && !self.failed.contains(&final_key) {
                match load_parts(&self.cache, &final_key.0) {
                    Ok(parts) => Some(parts),
                    Err(error) => {
                        eprintln!("[dice] final_state 载入失败: {error}");
                        self.failed.insert(final_key.clone());
                        None
                    }
                }
            } else {
                None
            };

            // 结果已下载完成时直接从终态开始，不再播一轮初态。
            let initial = if final_state.is_some() {
                None
            } else if initial_ready && !self.failed.contains(&initial_key) {
                match load_parts(&self.cache, &initial_key.0) {
                    Ok(parts) => Some(parts),
                    Err(error) => {
                        eprintln!("[dice] initial_state 载入失败: {error}");
                        self.failed.insert(initial_key.clone());
                        None
                    }
                }
            } else {
                None
            };
            if initial.is_none() && final_state.is_none() {
                return false;
            }

            let play_result = final_state.is_some() && unread && !self.played.contains(&message_id);
            let looping = final_state.is_none();
            let mut final_state = final_state;
            if let Some(parts) = final_state.as_mut() {
                prepare_result(parts, play_result);
            }
            remember_played = play_result;
            self.entries.insert(
                message_id,
                Playback {
                    initial,
                    final_state,
                    initial_key,
                    final_key: final_key.clone(),
                    looping,
                    unread,
                    success_emitted: false,
                    confetti_allowed: unread && outgoing,
                    confetti_started: None,
                    play_result,
                },
            );
            self.touch(message_id);
        } else {
            let mut remember = false;
            {
                let Some(entry) = self.entries.get_mut(&message_id) else {
                    return false;
                };
                entry.unread |= unread;
                if entry.final_key != final_key {
                    entry.final_key = final_key.clone();
                    if entry.final_state.is_none()
                        && final_ready
                        && !self.failed.contains(&final_key)
                    {
                        match load_parts(&self.cache, &final_key.0) {
                            Ok(parts) => entry.final_state = Some(parts),
                            Err(error) => {
                                eprintln!("[dice] final_state 载入失败: {error}");
                                remember = true;
                            }
                        }
                    }
                }
            }
            if remember {
                self.failed.insert(final_key.clone());
            }
            self.touch(message_id);
        }
        if remember_played {
            self.mark_played(message_id);
        }

        {
            let Some(entry) = self.entries.get_mut(&message_id) else {
                return false;
            };
            let at_boundary = entry.initial.as_ref().is_some_and(|initial| {
                initial.reels.frame() == 0
                    || initial.reels.frame().saturating_add(1) >= initial.frame_count()
            });
            if entry.looping && entry.final_state.is_some() && at_boundary {
                entry.looping = false;
                let play = entry.unread && !self.played.contains(&message_id);
                entry.play_result = play;
                if let Some(parts) = entry.final_state.as_mut() {
                    if play {
                        begin_result(parts, false);
                    } else {
                        park_result(parts);
                    }
                }
                remember_played = play;
            }
        }
        if remember_played {
            self.mark_played(message_id);
        }

        // 条目 / 当前阶段可能已被 LRU 淘汰：按「还没准备好」返回 false，不 panic（H12）。
        let Some(entry) = self.entries.get_mut(&message_id) else {
            return false;
        };
        let looping = entry.looping;
        let parts = if looping {
            entry.initial.as_mut()
        } else {
            entry.final_state.as_mut()
        };
        let Some(parts) = parts else {
            return false;
        };
        if looping || entry.play_result {
            parts.reels.play();
            if let Some(lever) = parts.lever.as_mut() {
                lever.play();
            }
        }

        let dt = ui.input(|input| input.stable_dt).clamp(0.0, 0.1);
        let tick = parts.reels.advance(Duration::from_secs_f32(dt));
        if let Some(lever) = parts.lever.as_mut() {
            let lever_tick = lever.advance(Duration::from_secs_f32(dt));
            if lever_tick.finished {
                lever.seek(lever.frame_count().saturating_sub(1));
            }
        }
        let resolution = rect.width().max(16.0).round() as u32;
        parts
            .reels
            .set_display(resolution, resolution, ui.ctx().pixels_per_point());
        if let Some(lever) = parts.lever.as_mut() {
            lever.set_display(resolution, resolution, ui.ctx().pixels_per_point());
        }
        let resolution = parts.reels.resolution();
        if tick.changed || parts.texture.is_none() || parts.resolution != resolution {
            match composite_frame(&self.cache, parts, resolution) {
                Ok(image) => {
                    if parts.texture.is_none() || parts.resolution != resolution {
                        parts.texture = Some(ui.ctx().load_texture(
                            format!("dice:{message_id}"),
                            image,
                            TextureOptions::LINEAR,
                        ));
                    } else if let Some(texture) = parts.texture.as_mut() {
                        texture.set(image, TextureOptions::LINEAR);
                    }
                    parts.resolution = resolution;
                }
                Err(error) => eprintln!("[dice] 渲染失败: {error}"),
            }
        }

        let frame = parts.reels.frame();
        if !looping
            && entry.play_result
            && !entry.success_emitted
            && entry.confetti_allowed
            && item.success_animation_frame_number > 0
            && frame == item.success_animation_frame_number as u32
        {
            entry.success_emitted = true;
            entry.confetti_started = Some(ui.input(|input| input.time));
        }
        if !looping && tick.finished {
            parts
                .reels
                .seek(parts.reels.frame_count().saturating_sub(1));
            entry.play_result = false;
        }
        if let Some(texture) = parts.texture.as_ref() {
            ui.painter().image(
                texture.id(),
                rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        if let Some(started) = entry.confetti_started {
            paint_confetti(ui, rect.center(), started);
        }
        if parts.reels.is_playing() || parts.lever.as_ref().is_some_and(Player::is_playing) {
            ui.ctx()
                .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
        }
        parts.texture.is_some()
    }

    pub fn pause(&mut self, message_id: u64) {
        if let Some(entry) = self.entries.get_mut(&message_id) {
            if entry.looping {
                if let Some(parts) = entry.initial.as_mut() {
                    parts.reels.pause();
                    if let Some(lever) = parts.lever.as_mut() {
                        lever.pause();
                    }
                }
            } else if let Some(parts) = entry.final_state.as_mut() {
                parts.reels.pause();
                if let Some(lever) = parts.lever.as_mut() {
                    lever.pause();
                }
            }
        }
    }

    fn touch(&mut self, message_id: u64) {
        self.order.retain(|id| *id != message_id);
        self.order.push(message_id);
        while self.order.len() > MAX_PLAYERS {
            if let Some(oldest) = self.order.first().copied() {
                self.entries.remove(&oldest);
                self.order.remove(0);
            }
        }
    }

    fn mark_played(&mut self, message_id: u64) {
        if self.played.insert(message_id) {
            self.played_order.push(message_id);
            while self.played_order.len() > MAX_PLAYED {
                let oldest = self.played_order.remove(0);
                self.played.remove(&oldest);
            }
        }
    }
}

fn player(cache: Arc<Mutex<AnimCache>>, source: Arc<AnimSource>) -> Player {
    let mut player = Player::new(cache, source);
    player.play();
    player
}

/// 终态就绪时决定从第一帧播放还是停在末帧（对应）。
fn prepare_result(parts: &mut Parts, play: bool) {
    parts.reels.set_looping(false);
    if play {
        begin_result(parts, true);
    } else {
        park_result(parts);
    }
}

/// 把终态卷轴从第一帧开始播放。`restart_lever=false` 用于初态循环结束后接结果：
/// TDLib 规定拉杆只在初态拉一次，切终态时也保留已经落下的拉杆。
fn begin_result(parts: &mut Parts, restart_lever: bool) {
    parts.reels.set_looping(false);
    parts.reels.seek(0);
    parts.reels.play();
    if let Some(lever) = parts.lever.as_mut() {
        if restart_lever {
            lever.seek(0);
            lever.play();
        } else {
            lever.pause();
            lever.seek(lever.frame_count().saturating_sub(1));
        }
    }
}

fn park_result(parts: &mut Parts) {
    parts.reels.set_looping(false);
    parts.reels.pause();
    parts
        .reels
        .seek(parts.reels.frame_count().saturating_sub(1));
    if let Some(lever) = parts.lever.as_mut() {
        lever.pause();
        lever.seek(lever.frame_count().saturating_sub(1));
    }
}

fn load_source(
    cache: &Arc<Mutex<AnimCache>>,
    path: &std::path::Path,
) -> lottie_player::Result<Arc<AnimSource>> {
    let bytes =
        std::fs::read(path).map_err(|error| lottie_player::AnimError::Decode(error.to_string()))?;
    cache
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .load(&bytes)
}

fn load_parts(
    cache: &Arc<Mutex<AnimCache>>,
    paths: &[(i32, PathBuf)],
) -> lottie_player::Result<Parts> {
    let source = if paths.len() == 1 {
        load_source(cache, &paths[0].1)?
    } else if paths.len() == 5 {
        let left = std::fs::read(&paths[1].1)
            .map_err(|error| lottie_player::AnimError::Decode(error.to_string()))?;
        let center = std::fs::read(&paths[2].1)
            .map_err(|error| lottie_player::AnimError::Decode(error.to_string()))?;
        let right = std::fs::read(&paths[3].1)
            .map_err(|error| lottie_player::AnimError::Decode(error.to_string()))?;
        let json = merge_reels(&left, &center, &right)?;
        cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .load(&json)?
    } else {
        return Err(lottie_player::AnimError::Decode(
            "骰子状态文件不完整".into(),
        ));
    };
    let background = (paths.len() == 5)
        .then(|| load_source(cache, &paths[0].1))
        .transpose()?;
    let lever = (paths.len() == 5)
        .then(|| load_source(cache, &paths[4].1))
        .transpose()?
        .map(|source| {
            let mut player = player(Arc::clone(cache), source);
            player.set_looping(false);
            player
        });
    Ok(Parts {
        reels: player(Arc::clone(cache), source),
        background,
        lever,
        texture: None,
        resolution: 0,
    })
}

fn paths_ready(paths: &[(i32, PathBuf)]) -> bool {
    !paths.is_empty() && paths.iter().all(|(_, path)| path.is_file())
}

/// 把还没落盘的骰子文件交给下载队列（普通骰子 1 个，老虎机 5 个）。
pub fn missing_files(item: &DiceItem, output: &mut Vec<i32>) {
    for state in [&item.initial_state, &item.final_state] {
        for (file_id, path) in state_paths(state) {
            if file_id > 0 && !path.is_file() {
                output.push(file_id);
            }
        }
    }
}

fn state_paths(state: &Option<DiceState>) -> Vec<(i32, PathBuf)> {
    let stickers: Vec<&StickerItem> = match state {
        Some(DiceState::Regular(sticker)) => vec![sticker],
        Some(DiceState::SlotMachine(slot)) => slot_stickers(slot),
        None => Vec::new(),
    };
    stickers
        .into_iter()
        .map(|sticker| {
            (
                sticker.file_id,
                resolve_local(sticker.file_id, sticker.local_path.as_deref()).unwrap_or_default(),
            )
        })
        .collect()
}

fn slot_stickers(slot: &DiceSlotMachine) -> Vec<&StickerItem> {
    vec![
        &slot.background,
        &slot.left_reel,
        &slot.center_reel,
        &slot.right_reel,
        &slot.lever,
    ]
}

fn composite_frame(
    cache: &Arc<Mutex<AnimCache>>,
    parts: &mut Parts,
    resolution: u32,
) -> lottie_player::Result<ColorImage> {
    let mut pixels = if let Some(background) = parts.background.as_ref() {
        // 静态外壳：有第 1 帧就用第 1 帧，否则用第 0 帧
        // 每帧只复制已经光栅化好的结果，不重复渲染。
        let frame = if background.frames() > 1 { 1 } else { 0 };
        cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .frame(background, resolution, frame)?
            .pixels
            .as_ref()
            .clone()
    } else {
        vec![0; resolution as usize * resolution as usize]
    };
    let frame = parts.reels.render()?;
    source_over(&mut pixels, &frame.pixels);
    if let Some(lever) = parts.lever.as_mut() {
        let frame = lever.render()?;
        source_over(&mut pixels, &frame.pixels);
    }
    let mut bytes = Vec::with_capacity(pixels.len() * 4);
    for pixel in pixels {
        bytes.extend_from_slice(&pixel.to_le_bytes());
    }
    Ok(ColorImage::from_rgba_premultiplied(
        [resolution as usize, resolution as usize],
        &bytes,
    ))
}

/// tlottie 的像素是预乘 alpha 的 0xAABBGGRR；合成要按预乘公式
/// `src + dst * (1 - src.a)`，否则半透明边缘会被二次乘暗。
fn source_over(destination: &mut [u32], source: &[u32]) {
    for (background, foreground) in destination.iter_mut().zip(source) {
        let alpha = *foreground >> 24;
        if alpha == 0 {
            continue;
        }
        if alpha == 255 {
            *background = *foreground;
            continue;
        }
        let inverse = 255 - alpha;
        let background_alpha = *background >> 24;
        let blend =
            |foreground: u32, background: u32| (foreground + background * inverse / 255).min(255);
        let red = blend(*foreground & 0xff, *background & 0xff);
        let green = blend((*foreground >> 8) & 0xff, (*background >> 8) & 0xff);
        let blue = blend((*foreground >> 16) & 0xff, (*background >> 16) & 0xff);
        let alpha = blend(alpha, background_alpha);
        *background = (alpha << 24) | (blue << 16) | (green << 8) | red;
    }
}

fn paint_confetti(ui: &Ui, center: egui::Pos2, started: f64) {
    const COLORS: [egui::Color32; 6] = [
        egui::Color32::from_rgb(0x2c, 0xbc, 0xe8),
        egui::Color32::from_rgb(0x9e, 0x04, 0xd0),
        egui::Color32::from_rgb(0xfe, 0xcb, 0x02),
        egui::Color32::from_rgb(0xfd, 0x23, 0x57),
        egui::Color32::from_rgb(0x27, 0x8c, 0xfe),
        egui::Color32::from_rgb(0x59, 0xb8, 0x6c),
    ];
    let age = (ui.input(|input| input.time) - started).max(0.0) as f32;
    let progress = age / 2.8;
    if progress >= 1.0 {
        return;
    }
    for index in 0..36 {
        let seed = index as f32;
        let angle = seed * 2.399_963;
        let speed = 45.0 + (seed * 17.0 % 55.0);
        let position = center
            + egui::vec2(angle.cos(), angle.sin() * 0.65) * speed * progress
            + egui::vec2(0.0, 55.0 * progress * progress);
        let size = egui::vec2(3.0 + seed % 3.0, 6.0 + seed % 4.0);
        let color = COLORS[index % COLORS.len()].gamma_multiply(1.0 - progress);
        ui.painter()
            .rect_filled(Rect::from_center_size(position, size), 1, color);
    }
    ui.ctx()
        .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
}

/// 切换账号 / 会话时清空：message id 只在会话内唯一，复用会让另一个会话的骰子
/// 继承上一段的播放进度和终态。
pub fn reset() {
    DICE_RUNTIME.with(|cell| {
        let mut runtime = cell.borrow_mut();
        runtime.entries.clear();
        runtime.order.clear();
        runtime.failed.clear();
        runtime.played.clear();
        runtime.played_order.clear();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sticker(file_id: i32, asset: &str) -> StickerItem {
        StickerItem {
            file_id,
            local_path: Some(
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("assets")
                    .join("animations")
                    .join(asset),
            ),
            ..Default::default()
        }
    }

    fn item(final_asset: Option<&str>, value: i32) -> DiceItem {
        DiceItem {
            emoji: "🎲".to_owned(),
            value,
            initial_state: Some(DiceState::Regular(sticker(1, "ChangeNumber.tgs"))),
            final_state: final_asset.map(|asset| DiceState::Regular(sticker(2, asset))),
            success_animation_frame_number: 0,
        }
    }

    fn paint(
        ctx: &egui::Context,
        runtime: &mut DiceRuntime,
        item: &DiceItem,
        unread: bool,
        outgoing: bool,
        time: &mut f64,
    ) -> bool {
        let mut painted = false;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 400.0),
            )),
            time: Some(*time),
            ..Default::default()
        };
        *time += 1.0 / 60.0;
        let mut output = ctx.run_ui(input, |ui| {
            painted = runtime.paint(
                ui,
                7,
                Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(64.0, 64.0)),
                item,
                unread,
                outgoing,
            );
        });
        output.textures_delta.clear();
        painted
    }

    #[test]
    fn source_over_uses_premultiplied_alpha() {
        let mut destination = [0x00_10_20_30];
        source_over(&mut destination, &[0x80_80_40_20]);
        assert_eq!(destination[0], 0x80_87_4f_37);
    }

    #[test]
    fn state_paths_keep_unigram_slot_layer_order() {
        let state = Some(DiceState::SlotMachine(DiceSlotMachine {
            background: StickerItem {
                file_id: 1,
                ..Default::default()
            },
            lever: StickerItem {
                file_id: 5,
                ..Default::default()
            },
            left_reel: StickerItem {
                file_id: 2,
                ..Default::default()
            },
            center_reel: StickerItem {
                file_id: 3,
                ..Default::default()
            },
            right_reel: StickerItem {
                file_id: 4,
                ..Default::default()
            },
        }));
        let ids: Vec<_> = state_paths(&state).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, [1, 2, 3, 4, 5]);
    }

    #[test]
    fn playback_resumes_after_leaving_and_returning_to_view() {
        let ctx = egui::Context::default();
        let mut runtime = DiceRuntime::new();
        let item = item(None, 0);
        let mut time = 0.0;

        assert!(paint(&ctx, &mut runtime, &item, true, false, &mut time));
        for _ in 0..4 {
            paint(&ctx, &mut runtime, &item, true, false, &mut time);
        }
        let before = runtime
            .entries
            .get(&7)
            .unwrap()
            .initial
            .as_ref()
            .unwrap()
            .reels
            .frame();
        assert!(before > 0);

        runtime.pause(7);
        for _ in 0..4 {
            paint(&ctx, &mut runtime, &item, true, false, &mut time);
        }
        let entry = runtime.entries.get(&7).unwrap();
        let frame = entry.initial.as_ref().unwrap().reels.frame();
        assert!(frame > before, "回到视口后应继续播放，而不是停在离屏前的帧");
    }

    #[test]
    fn settled_result_starts_on_the_last_frame_without_loading_initial() {
        let ctx = egui::Context::default();
        let mut runtime = DiceRuntime::new();
        let item = item(Some("BusinessBots.tgs"), 5);
        let mut time = 0.0;

        assert!(paint(&ctx, &mut runtime, &item, false, false, &mut time));
        let entry = runtime.entries.get(&7).unwrap();
        assert!(entry.initial.is_none());
        let parts = entry.final_state.as_ref().unwrap();
        assert!(!entry.looping);
        assert!(!entry.play_result);
        assert_eq!(parts.reels.frame(), parts.reels.frame_count() - 1);
    }

    #[test]
    fn unread_result_starts_on_the_first_frame() {
        let ctx = egui::Context::default();
        let mut runtime = DiceRuntime::new();
        let item = item(Some("BusinessBots.tgs"), 5);
        let mut time = 0.0;

        assert!(paint(&ctx, &mut runtime, &item, true, true, &mut time));
        let entry = runtime.entries.get(&7).unwrap();
        assert!(entry.initial.is_none());
        let parts = entry.final_state.as_ref().unwrap();
        assert!(!entry.looping);
        assert!(entry.play_result);
        assert!(
            parts.reels.frame() <= 1,
            "未读结果应从开头播放，实际帧 {}",
            parts.reels.frame()
        );
        assert!(runtime.played.contains(&7));
    }

    #[test]
    fn played_result_stays_parked_after_runtime_eviction() {
        let ctx = egui::Context::default();
        let mut runtime = DiceRuntime::new();
        let item = item(Some("BusinessBots.tgs"), 5);
        let mut time = 0.0;

        assert!(paint(&ctx, &mut runtime, &item, true, true, &mut time));
        assert!(runtime.played.contains(&7));

        runtime.entries.remove(&7);
        runtime.order.clear();
        assert!(paint(&ctx, &mut runtime, &item, true, true, &mut time));
        let entry = runtime.entries.get(&7).unwrap();
        let parts = entry.final_state.as_ref().unwrap();
        assert!(!entry.play_result);
        assert_eq!(parts.reels.frame(), parts.reels.frame_count() - 1);
    }

    #[test]
    fn result_takes_over_after_the_initial_loop_boundary() {
        let ctx = egui::Context::default();
        let mut runtime = DiceRuntime::new();
        let mut time = 0.0;

        let rolling = item(None, 0);
        assert!(paint(&ctx, &mut runtime, &rolling, true, true, &mut time));
        for _ in 0..8 {
            paint(&ctx, &mut runtime, &rolling, true, true, &mut time);
        }

        let settled = item(Some("BusinessBots.tgs"), 6);
        paint(&ctx, &mut runtime, &settled, true, true, &mut time);
        assert!(
            runtime.entries.get(&7).unwrap().looping,
            "结果已就绪时也要等掷出动走到循环边界"
        );

        for _ in 0..400 {
            paint(&ctx, &mut runtime, &settled, true, true, &mut time);
        }
        let entry = runtime.entries.get(&7).unwrap();
        let parts = entry.final_state.as_ref().unwrap();
        assert!(!entry.looping);
        assert!(!entry.play_result);
        assert!(!parts.reels.is_playing());
        assert_eq!(parts.reels.frame(), parts.reels.frame_count() - 1);
    }
}
