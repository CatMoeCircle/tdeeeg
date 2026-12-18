//! Stars 页头部的实时 3D 金星：IconMotion + glow 渲染 + 25 颗呼吸星芒。
//!
//! 交互：按下暂停、拖拽旋转、抬手回弹、轻点翻转，
//! 静止两秒后随机待机。状态仅存在 thread_local，不写入持久化 Settings。

use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, Sense, TextureHandle, TextureOptions, Ui, Vec2};

use crate::ui::components::star3d_gl::{self, DrawParams};
use crate::ui::components::star3d_motion::IconMotion;

const STAGE_SIZE: f32 = 156.0;
const MAX_STEP: f32 = 0.1;
const TAP_SLOP: f32 = 8.0;
const TAP_TIMEOUT: Duration = Duration::from_millis(400);
const RENDER_SCALE: f32 = 2.0;

#[derive(Clone, Copy)]
struct StarSparkle {
    x: f32,
    y: f32,
    size: f32,
    color: Color32,
    duration: f32,
    delay: f32,
}

const SPARKLES: [StarSparkle; 25] = [
    StarSparkle {
        x: 5.0,
        y: 30.0,
        size: 12.0,
        color: Color32::from_rgb(0xFD, 0xE6, 0x8A),
        duration: 2.4,
        delay: 0.2,
    },
    StarSparkle {
        x: 85.0,
        y: 12.0,
        size: 9.0,
        color: Color32::WHITE,
        duration: 3.0,
        delay: 0.9,
    },
    StarSparkle {
        x: 98.0,
        y: 54.0,
        size: 13.0,
        color: Color32::from_rgb(0xFC, 0xD3, 0x4D),
        duration: 2.6,
        delay: 1.4,
    },
    StarSparkle {
        x: 74.0,
        y: 92.0,
        size: 8.0,
        color: Color32::WHITE,
        duration: 3.2,
        delay: 0.5,
    },
    StarSparkle {
        x: 30.0,
        y: 97.0,
        size: 11.0,
        color: Color32::from_rgb(0xFD, 0xE6, 0x8A),
        duration: 2.8,
        delay: 1.8,
    },
    StarSparkle {
        x: 1.0,
        y: 68.0,
        size: 7.0,
        color: Color32::WHITE,
        duration: 2.2,
        delay: 1.1,
    },
    StarSparkle {
        x: 15.0,
        y: 4.0,
        size: 6.0,
        color: Color32::from_rgb(0xFC, 0xD3, 0x4D),
        duration: 3.0,
        delay: 0.35,
    },
    StarSparkle {
        x: 93.0,
        y: 90.0,
        size: 7.0,
        color: Color32::from_rgb(0xFD, 0xE6, 0x8A),
        duration: 2.5,
        delay: 1.6,
    },
    StarSparkle {
        x: 48.0,
        y: 2.0,
        size: 6.0,
        color: Color32::WHITE,
        duration: 2.7,
        delay: 0.55,
    },
    StarSparkle {
        x: 63.0,
        y: 3.0,
        size: 4.0,
        color: Color32::from_rgb(0xFD, 0xE6, 0x8A),
        duration: 3.4,
        delay: 1.95,
    },
    StarSparkle {
        x: 2.0,
        y: 18.0,
        size: 7.0,
        color: Color32::from_rgb(0xFC, 0xD3, 0x4D),
        duration: 2.9,
        delay: 1.15,
    },
    StarSparkle {
        x: 2.0,
        y: 47.0,
        size: 5.0,
        color: Color32::WHITE,
        duration: 2.3,
        delay: 0.4,
    },
    StarSparkle {
        x: 96.0,
        y: 22.0,
        size: 6.0,
        color: Color32::from_rgb(0xFD, 0xE6, 0x8A),
        duration: 3.1,
        delay: 1.5,
    },
    StarSparkle {
        x: 96.0,
        y: 74.0,
        size: 8.0,
        color: Color32::from_rgb(0xFC, 0xD3, 0x4D),
        duration: 2.7,
        delay: 0.8,
    },
    StarSparkle {
        x: 18.0,
        y: 99.0,
        size: 6.0,
        color: Color32::WHITE,
        duration: 2.5,
        delay: 2.0,
    },
    StarSparkle {
        x: 60.0,
        y: 100.0,
        size: 5.0,
        color: Color32::from_rgb(0xFD, 0xE6, 0x8A),
        duration: 3.3,
        delay: 1.0,
    },
    StarSparkle {
        x: 82.0,
        y: 98.0,
        size: 7.0,
        color: Color32::from_rgb(0xFC, 0xD3, 0x4D),
        duration: 2.8,
        delay: 0.3,
    },
    StarSparkle {
        x: 45.0,
        y: 6.0,
        size: 3.0,
        color: Color32::WHITE,
        duration: 2.2,
        delay: 1.4,
    },
    StarSparkle {
        x: 12.0,
        y: 40.0,
        size: 4.0,
        color: Color32::from_rgb(0xFD, 0xE6, 0x8A),
        duration: 3.5,
        delay: 0.2,
    },
    StarSparkle {
        x: 90.0,
        y: 8.0,
        size: 3.0,
        color: Color32::from_rgb(0xFC, 0xD3, 0x4D),
        duration: 2.6,
        delay: 2.2,
    },
    StarSparkle {
        x: 99.0,
        y: 88.0,
        size: 5.0,
        color: Color32::WHITE,
        duration: 3.0,
        delay: 1.3,
    },
    StarSparkle {
        x: 8.0,
        y: 58.0,
        size: 3.0,
        color: Color32::from_rgb(0xFC, 0xD3, 0x4D),
        duration: 2.4,
        delay: 0.7,
    },
    StarSparkle {
        x: 40.0,
        y: 92.0,
        size: 4.0,
        color: Color32::from_rgb(0xFD, 0xE6, 0x8A),
        duration: 3.2,
        delay: 1.7,
    },
    StarSparkle {
        x: 78.0,
        y: 4.0,
        size: 3.0,
        color: Color32::from_rgb(0xFC, 0xD3, 0x4D),
        duration: 2.9,
        delay: 0.9,
    },
    StarSparkle {
        x: 24.0,
        y: 12.0,
        size: 3.0,
        color: Color32::from_rgb(0xFD, 0xE6, 0x8A),
        duration: 2.7,
        delay: 2.1,
    },
];

struct ViewState {
    motion: IconMotion,
    last_tick: Instant,
    alpha: f32,
    x_offset: f32,
    time: f32,
    pointer_down: bool,
    origin: Option<Pos2>,
    press_time: Option<Instant>,
    last_position: Option<Pos2>,
    drag_distance: f32,
}

impl ViewState {
    fn new() -> Self {
        Self {
            motion: IconMotion::new(),
            last_tick: Instant::now(),
            alpha: 1.0,
            x_offset: 0.0,
            time: 0.0,
            pointer_down: false,
            origin: None,
            press_time: None,
            last_position: None,
            drag_distance: 0.0,
        }
    }

    fn pointer_pressed(&mut self, position: Pos2, origin: Pos2) {
        self.pointer_down = true;
        self.origin = Some(origin);
        self.press_time = Some(Instant::now());
        self.last_position = Some(position);
        self.drag_distance = 0.0;
        self.motion.press();
    }

    fn pointer_moved(&mut self, position: Pos2) {
        if !self.pointer_down {
            return;
        }
        if let Some(previous) = self.last_position {
            let dx = previous.x - position.x;
            let dy = previous.y - position.y;
            self.drag_distance += (dx * dx + dy * dy).sqrt();
            self.motion.drag(dx, dy);
        }
        self.last_position = Some(position);
    }

    fn pointer_released(&mut self, position: Pos2, allow_tap: bool) {
        if !self.pointer_down {
            return;
        }
        self.pointer_down = false;
        self.motion.release();
        let tapped = allow_tap
            && self.drag_distance <= TAP_SLOP
            && self
                .press_time
                .is_some_and(|started| started.elapsed() <= TAP_TIMEOUT);
        if tapped {
            if let Some(origin) = self.origin {
                let radius = STAGE_SIZE * 0.5;
                self.motion.tap(
                    (radius - (position.x - origin.x)) / radius,
                    (radius - (position.y - origin.y)) / radius,
                );
            }
        }
        self.press_time = None;
        self.last_position = None;
        self.origin = None;
    }
}

/// 降级用：1×1 全透明图像，贴到哪都看不见，但让失败路径也有合法返回值。
fn transparent_image() -> egui::ColorImage {
    egui::ColorImage::from_rgba_premultiplied([1, 1], &[0, 0, 0, 0])
}

/// 降级用：把透明贴图缓存进星芒槽位并返回，失败后这个槽位不再逐帧重试。
fn cache_blank_sparkle(
    ui: &Ui,
    slot: &mut [Option<TextureHandle>; 3],
    index: usize,
) -> TextureHandle {
    let texture = ui.ctx().load_texture(
        format!("stars-sparkle-{index}-fallback"),
        transparent_image(),
        TextureOptions::LINEAR,
    );
    slot[index] = Some(texture.clone());
    texture
}

thread_local! {
    static STATE: RefCell<Option<ViewState>> = const { RefCell::new(None) };
    static FRONT_TEXTURE: RefCell<Option<TextureHandle>> = const { RefCell::new(None) };
    static SPARKLE_TEXTURES: RefCell<[Option<TextureHandle>; 3]> = const { RefCell::new([None, None, None]) };
}

/// 在 156pt 的舞台位置画原版 3D 金星。stage_rect 由调用方分配，避免重复占位。
pub fn show(ui: &mut Ui, stage_rect: Rect) {
    let gl_ready = star3d_gl::available();
    let mut pose = (0.0f32, 0.0f32, 0.0f32, 1.0f32, 0.0f32);
    let response = ui.interact(
        stage_rect,
        ui.scope_id().with("stars_hero_3d"),
        Sense::click_and_drag(),
    );
    let pointer = response.interact_pointer_pos();

    STATE.with(|slot| {
        let mut slot = slot.borrow_mut();
        let state = slot.get_or_insert_with(ViewState::new);
        let now = Instant::now();
        let step = now
            .duration_since(state.last_tick)
            .as_secs_f32()
            .clamp(0.0, MAX_STEP);
        state.last_tick = now;
        state.motion.advance(step);
        state.x_offset = (state.x_offset + step * 0.03).fract();
        state.time += step;

        if response.is_pointer_button_down_on() && !state.pointer_down {
            if let Some(position) = pointer {
                state.pointer_pressed(position, stage_rect.min);
            }
        }
        if let Some(position) = pointer {
            if state.pointer_down {
                state.pointer_moved(position);
            }
        }
        if !response.is_pointer_button_down_on() && state.pointer_down {
            state.pointer_released(pointer.unwrap_or(stage_rect.center()), response.clicked());
        }
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(if state.pointer_down {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
        let (yaw, pitch, lift) = state.motion.angles();
        pose = (yaw, pitch, lift, state.alpha, state.x_offset);
    });

    let seconds = hero_clock();
    let float_shift = -1.5 + 1.5 * (std::f32::consts::TAU * seconds / 4.0).cos();
    let draw_rect = stage_rect.translate(Vec2::new(0.0, float_shift));
    let (yaw, pitch, lift, alpha, x_offset) = pose;

    if gl_ready && star3d_gl::ready() {
        let ppp = ui.ctx().pixels_per_point().max(0.01);
        let pixels = (STAGE_SIZE * ppp * RENDER_SCALE)
            .round()
            .clamp(128.0, 1024.0) as i32;
        star3d_gl::paint(
            ui,
            draw_rect,
            DrawParams {
                yaw_deg: yaw,
                pitch_deg: pitch,
                lift,
                alpha,
                x_offset,
                width_px: pixels,
                height_px: pixels,
            },
        );
    } else {
        paint_front(ui, draw_rect);
    }
    paint_sparkles(ui, stage_rect, seconds);

    // 页面可见时持续到 60fps；隐藏页不会调用本组件，因此不会空转。
    ui.ctx()
        .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
}

fn hero_clock() -> f32 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f32()
}

fn paint_front(ui: &Ui, rect: Rect) {
    let texture = FRONT_TEXTURE.with(|slot| {
        if let Some(texture) = slot.borrow().as_ref() {
            return Some(texture.clone());
        }
        let bytes = crate::assets::bytes("assets/star/star-front.png");
        // 降级：内置 PNG 解不开就缓存一张 1×1 透明贴图 —— 3D 不可用时这一层不画，
        // 也不逐帧重试刷日志。
        let image = match image::load_from_memory_with_format(bytes, image::ImageFormat::Png) {
            Ok(image) => image.to_rgba8(),
            Err(error) => {
                eprintln!("[star3d] 内置星星正面贴图解码失败，跳过：{error}");
                let texture = ui.ctx().load_texture(
                    "stars-hero-front-fallback",
                    transparent_image(),
                    TextureOptions::LINEAR,
                );
                *slot.borrow_mut() = Some(texture.clone());
                return Some(texture);
            }
        };
        let color_image = egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        );
        let texture =
            ui.ctx()
                .load_texture("stars-hero-front", color_image, TextureOptions::LINEAR);
        *slot.borrow_mut() = Some(texture.clone());
        Some(texture)
    });
    // 降级：贴图解不出来时本帧留空（星星位置保持占位，其它星芒 / 布局不受影响）。
    let Some(texture) = texture else {
        return;
    };
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn paint_sparkles(ui: &Ui, stage_rect: Rect, seconds: f32) {
    for sparkle in SPARKLES {
        let phase = ((seconds + sparkle.delay) % sparkle.duration) / sparkle.duration;
        let key = if phase < 0.5 {
            phase * 2.0
        } else {
            (1.0 - phase) * 2.0
        };
        let eased = 0.5 - 0.5 * (std::f32::consts::PI * key).cos();
        let size = sparkle.size * (0.4 + 0.6 * eased);
        let center = Pos2::new(
            stage_rect.left() + stage_rect.width() * sparkle.x / 100.0,
            stage_rect.top() + stage_rect.height() * sparkle.y / 100.0,
        );
        let rect = Rect::from_center_size(center, Vec2::splat(size));
        // 降级：单颗星芒贴图解不出来就跳过它，其余星芒照常画。
        let Some(texture) = sparkle_texture(ui, sparkle.color) else {
            continue;
        };
        let alpha = ((0.15 + 0.8 * eased) * 255.0).round().clamp(0.0, 255.0) as u8;
        ui.painter().image(
            texture.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::from_rgba_unmultiplied(255, 255, 255, alpha),
        );
    }
}

fn sparkle_texture(ui: &Ui, color: Color32) -> Option<TextureHandle> {
    let index = if color == Color32::WHITE {
        1
    } else if color.r() > 0xFC && color.g() > 0xD0 {
        2
    } else {
        0
    };
    SPARKLE_TEXTURES.with(|slot| {
        if let Some(texture) = slot.borrow()[index].as_ref() {
            return Some(texture.clone());
        }
        let svg = crate::assets::text("assets/star/sparkle.svg");
        // 降级：内置资源解不开就缓存一张 1×1 透明贴图 —— 这颗星芒不画，也不逐帧重试刷日志。
        let tree =
            match resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default()) {
                Ok(tree) => tree,
                Err(error) => {
                    eprintln!("[star3d] 内置星星 SVG 解析失败，跳过星芒：{error}");
                    let mut textures = slot.borrow_mut();
                    return Some(cache_blank_sparkle(ui, &mut textures, index));
                }
            };
        // 降级：贴图分配失败（内存不足）同样缓存透明贴图，这颗星芒不画。
        let mut pixmap = match resvg::tiny_skia::Pixmap::new(36, 36) {
            Some(pixmap) => pixmap,
            None => {
                eprintln!("[star3d] 星星星芒贴图分配失败，跳过");
                let mut textures = slot.borrow_mut();
                return Some(cache_blank_sparkle(ui, &mut textures, index));
            }
        };
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(1.5, 1.5),
            &mut pixmap.as_mut(),
        );
        let mut data = Vec::with_capacity(36 * 36 * 4);
        for pixel in pixmap.data().chunks_exact(4) {
            let alpha = pixel[3] as u32;
            data.push(((color.r() as u32 * alpha) / 255) as u8);
            data.push(((color.g() as u32 * alpha) / 255) as u8);
            data.push(((color.b() as u32 * alpha) / 255) as u8);
            data.push(pixel[3]);
        }
        let image = egui::ColorImage::from_rgba_premultiplied([36, 36], &data);
        let texture = ui.ctx().load_texture(
            format!("stars-sparkle-{index}"),
            image,
            TextureOptions::LINEAR,
        );
        let mut slot = slot.borrow_mut();
        slot[index] = Some(texture.clone());
        Some(texture)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparkle_cycle_stays_in_expected_range() {
        for sparkle in SPARKLES {
            for sample in 0..100 {
                let seconds = sample as f32 * 0.05;
                let phase = ((seconds + sparkle.delay) % sparkle.duration) / sparkle.duration;
                let key = if phase < 0.5 {
                    phase * 2.0
                } else {
                    (1.0 - phase) * 2.0
                };
                let eased = 0.5 - 0.5 * (std::f32::consts::PI * key).cos();
                assert!((0.0..=1.0).contains(&eased));
            }
        }
    }
}
