//! 卡面贴纸层：收藏礼物按 TDLib areaPosition 百分比贴在卡面上。
//!
//! 位置 / 尺寸 / 旋转 / 圆角全部来自 areaPosition（对照 assets/td_api.tl：
//! x_percentage y_percentage width_percentage height_percentage rotation_angle
//! corner_radius_percentage），换算口径与 walletCardStickerRect 一致：
//! X / Y 是贴纸中心相对卡片宽 / 高的百分比，圆角按卡片**宽度**取百分比。
//!
//! 绘制顺序 WalletStickerLayer（「the gifts stuck on the wallet card
//! under its print」）：贴纸压在卡面纹理 / 点阵之上，文字、芯片与边缘光之下。
//!
//! 贴纸本身是礼物模型贴纸（nft.gift.model.sticker）。文件还没落盘时**整枚不画**
//! （不画占位、不画边框，也绝不画空白），只发起下载并稍后重绘；文件落盘后从大
//! 到小「贴」到卡面上，入场关键帧：1.5× 透明 → 淡入 → 0.96× → 1×，逐枚错峰 190ms。

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use eframe::egui::{self, Color32, Pos2, Rect, Ui, Vec2};

use crate::store::profile::AreaPosition;
use crate::tdlib::queue::Priority;

use super::animation::cubic_bezier;
use super::media::{paint_quad, texture, Tint};
use super::paint::Projection;
use super::state::StickerPlacement;

/// 贴纸在卡片坐标系里的矩形（设计稿单位，未投影）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StickerRect {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub rotation: f32,
    pub radius: f32,
}

/// areaPosition → 卡片内的像素矩形（walletCardStickerRect 同口径）。
///
/// 尺寸用传入卡片的**实际**宽高（不止 400×243 设计稿），所以缩略卡 84×51
/// 与大卡按同一套百分比等比缩放。
pub fn sticker_rect(position: AreaPosition, card_width: f32, card_height: f32) -> StickerRect {
    let width = (position.width as f32 / 100.0) * card_width;
    let height = (position.height as f32 / 100.0) * card_height;
    StickerRect {
        left: (position.x as f32 / 100.0) * card_width - width / 2.0,
        top: (position.y as f32 / 100.0) * card_height - height / 2.0,
        width,
        height,
        rotation: position.rotation as f32,
        radius: (position.corner_radius as f32 / 100.0) * card_width,
    }
}

/// 贴纸贴图边长（像素）：卡面贴纸最大约 34% × 470pt ≈ 160pt，2× DPI 取 256 足够。
const STICKER_TEXTURE: u32 = 256;

/// 入场动画：700ms cubic-bezier(0.2, 0.9, 0.3, 1.08)，逐枚延迟 index × 190ms。
const DROP_SECONDS: f64 = 0.7;
const DROP_STAGGER_SECONDS: f64 = 0.19;
const DROP_SCALE_START: f32 = 1.5;
const DROP_SCALE_SQUASH: f32 = 0.96;

/// `twc-sticker-drop` 关键帧：
/// 0% scale(1.5) opacity 0 → 45% opacity 1 → 72% scale(0.96) → 100% scale(1) opacity 1。
/// CSS 的 timing-function 逐段生效（缺省属性跨到下一个有关键帧的节点），这里同样分段。
pub(super) fn sticker_drop_pose(elapsed_seconds: f64) -> (f32, f32) {
    let t = (elapsed_seconds / DROP_SECONDS).clamp(0.0, 1.0) as f32;
    let ease = |u: f32| cubic_bezier(u, 0.2, 0.9, 0.3, 1.08);
    let scale = if t < 0.72 {
        DROP_SCALE_START + (DROP_SCALE_SQUASH - DROP_SCALE_START) * ease(t / 0.72)
    } else {
        DROP_SCALE_SQUASH + (1.0 - DROP_SCALE_SQUASH) * ease((t - 0.72) / 0.28)
    };
    let opacity = if t < 0.45 {
        ease(t / 0.45).clamp(0.0, 1.0)
    } else {
        1.0
    };
    (scale, opacity)
}

fn sticker_path(sticker: &crate::store::message::StickerItem) -> Option<std::path::PathBuf> {
    if let Some(path) = &sticker.local_path {
        if path.is_file() {
            return Some(path.clone());
        }
    }
    crate::store::media_files::get(sticker.file_id).filter(|path| path.is_file())
}

/// 贴纸在一次「卡片出现」里的入场状态。
///
/// 文件没落盘时 `started` 里不留记录；纹理第一次可用时才记下起始时刻，所以
/// 每枚贴纸都是「加载完毕 → 开始播放」，不会提前占位，也不会重复播放。
#[derive(Default)]
struct StickerRuntime {
    /// 上一帧绘制本卡片的 pass 号：用于识别卡片离开后再次出现（重新播放入场）。
    last_pass: Option<u64>,
    /// 本次出现中第一枚就绪贴纸的时刻：同批就绪的贴纸按索引在此基准上错峰。
    reveal_at: Option<f64>,
    /// 每枚贴纸的动画起始时刻，键是（file_id, 索引）。
    started: HashMap<(i32, usize), f64>,
}

impl StickerRuntime {
    fn begin_pass(&mut self, pass: u64) {
        let reappeared = match self.last_pass {
            Some(last) => pass > last.saturating_add(1),
            None => true,
        };
        if reappeared {
            self.reveal_at = None;
            self.started.clear();
        }
        self.last_pass = Some(pass);
    }
}

thread_local! {
    static STICKER_RUNTIME: RefCell<Vec<(egui::Id, StickerRuntime)>> =
        const { RefCell::new(Vec::new()) };
}

fn with_sticker_runtime<R>(
    id: egui::Id,
    pass: u64,
    run: impl FnOnce(&mut StickerRuntime) -> R,
) -> R {
    STICKER_RUNTIME.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.len() > 24 {
            slot.clear();
        }
        let index = match slot.iter().position(|(key, _)| *key == id) {
            Some(index) => index,
            None => {
                slot.push((id, StickerRuntime::default()));
                slot.len() - 1
            }
        };
        let runtime = &mut slot[index].1;
        runtime.begin_pass(pass);
        run(runtime)
    })
}

/// 贴纸四角：绕自身中心顺时针旋转（TDLib rotation_angle），再按 `scale` 绕同一中心
/// 缩放（入场动画），最后按卡片透视投影。
fn projected_quad(
    local: Rect,
    rotation_deg: f32,
    projection: &Projection,
    scale: f32,
) -> [Pos2; 4] {
    let center = local.center();
    let (sin, cos) = rotation_deg.to_radians().sin_cos();
    let rotate = |corner: Pos2| {
        let delta = (corner - center) * scale;
        center + Vec2::new(delta.x * cos - delta.y * sin, delta.x * sin + delta.y * cos)
    };
    [
        projection.project(rotate(local.left_top())),
        projection.project(rotate(local.right_top())),
        projection.project(rotate(local.right_bottom())),
        projection.project(rotate(local.left_bottom())),
    ]
}

/// 画一枚贴纸；返回 true = 本帧还在入场动画里（调用方需要继续重绘）。
fn paint_one(
    ui: &Ui,
    painter: &egui::Painter,
    placement: &StickerPlacement,
    index: usize,
    now: f64,
    runtime: &mut StickerRuntime,
    card: Rect,
    projection: &Projection,
) -> bool {
    let rect = sticker_rect(
        placement.position,
        card.width().max(1.0),
        card.height().max(1.0),
    );
    let local = Rect::from_min_size(
        Pos2::new(card.left() + rect.left, card.top() + rect.top),
        Vec2::new(rect.width, rect.height),
    );
    if local.width() < 1.0 || local.height() < 1.0 || !ui.is_rect_visible(local) {
        return false;
    }

    // 贴纸真图：文件落盘就画（TGS 首帧 / WebP）；没落盘就什么都不画，绝不用占位顶着。
    let texture = placement
        .sticker
        .as_ref()
        .and_then(sticker_path)
        // 贴纸用带白描边的一档：卡面给收藏礼物描一圈白，彩色贴纸压在蓝底上才有边界。
        // 图源自带白边的贴纸在 media::load 里会被识别出来、不再叠第二圈（用户要求）。
        .and_then(|path| texture(ui.ctx(), &path, STICKER_TEXTURE, Tint::KeepOutlined));
    let Some(texture) = texture else {
        if let Some(sticker) = &placement.sticker {
            if sticker.file_id > 0 {
                // 文件还在下载：排一次 downloadFile（调度器按 file_id 去重），稍后重绘。
                crate::ui::components::avatars::request_download(sticker.file_id, Priority::Low);
                ui.ctx().request_repaint_after(Duration::from_millis(200));
            }
        }
        return false;
    };

    let key = (
        placement
            .sticker
            .as_ref()
            .map_or(0, |sticker| sticker.file_id),
        index,
    );
    let start = *runtime.started.entry(key).or_insert_with(|| {
        let reveal_at = *runtime.reveal_at.get_or_insert(now);
        // 同批就绪的贴纸按索引错峰（每枚延迟 index * 190ms）；
        // 晚于自己档期才加载完的贴纸从加载完成这一刻开始，不再额外等待。
        (reveal_at + index as f64 * DROP_STAGGER_SECONDS).max(now)
    });
    let elapsed = now - start;
    if elapsed < 0.0 {
        // 错峰等待：这一枚还没轮到，先不画。
        return true;
    }

    let (anim_scale, opacity) = sticker_drop_pose(elapsed);
    let quad = projected_quad(local, rect.rotation, projection, anim_scale);
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    // 贴纸**不打投影**（用户要求）。卡面靠白描边把贴纸从蓝底上托出来，
    // 投影反而会在礼物图的透明孔洞里堆暗块，因此贴纸只保留白描边。
    // 入场透明度走顶点色（贴图是预乘 RGBA，白色 alpha 就是整体淡入）。
    paint_quad(painter, quad, &texture, Color32::from_white_alpha(alpha));
    elapsed < DROP_SECONDS
}

/// 贴纸层：卡面上所有收藏礼物。
pub(super) fn paint_stickers(
    ui: &Ui,
    painter: &egui::Painter,
    projection: &Projection,
    card: Rect,
    placements: &[StickerPlacement],
) {
    if placements.is_empty() {
        return;
    }
    let ctx = ui.ctx();
    let now = ui.input(|input| input.time);
    let pass = ctx.cumulative_pass_nr();
    let runtime_id = ui.scope_id().with("wallet_sticker_anim");
    let animating = with_sticker_runtime(runtime_id, pass, |runtime| {
        let mut animating = false;
        for (index, placement) in placements.iter().enumerate() {
            animating |= paint_one(
                ui, painter, placement, index, now, runtime, card, projection,
            );
        }
        animating
    });
    if animating {
        // 入场动画进行中：逐帧重绘。
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::message::{StickerFormat, StickerItem};
    use crate::store::profile::AreaPosition;
    use crate::ui::components::wallet_card::TiltState;

    fn placement(path: &std::path::Path) -> StickerPlacement {
        StickerPlacement {
            position: AreaPosition {
                x: 50.0,
                y: 50.0,
                width: 20.0,
                height: 30.0,
                rotation: 0.0,
                corner_radius: 0.0,
            },
            sticker: Some(StickerItem {
                format: StickerFormat::Webp,
                local_path: Some(path.to_path_buf()),
                ..StickerItem::default()
            }),
        }
    }

    fn input_at(time: f64) -> egui::RawInput {
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0)));
        input.time = Some(time);
        input
    }

    /// 跑一帧贴纸层，返回每个贴纸四边形的（宽, 高, 顶点 alpha）。
    fn run_frame(
        ctx: &egui::Context,
        time: f64,
        card: Rect,
        placements: &[StickerPlacement],
    ) -> Vec<(f32, f32, u8)> {
        let projection = Projection::new(card, TiltState::default());
        let mut output = ctx.run_ui(input_at(time), |ui| {
            paint_stickers(ui, ui.painter(), &projection, card, placements);
        });
        let shapes = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Mesh(mesh) if !mesh.vertices.is_empty() => {
                    let xs = mesh.vertices.iter().map(|vertex| vertex.pos.x);
                    let ys = mesh.vertices.iter().map(|vertex| vertex.pos.y);
                    let (min_x, max_x) =
                        xs.fold((f32::MAX, f32::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)));
                    let (min_y, max_y) =
                        ys.fold((f32::MAX, f32::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)));
                    let alpha = mesh.vertices.first().map_or(0, |vertex| vertex.color.a());
                    Some((max_x - min_x, max_y - min_y, alpha))
                }
                _ => None,
            })
            .collect();
        output.textures_delta.clear();
        shapes
    }

    fn temp_sticker_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "tdeeeg-wallet-sticker-{name}-{}.png",
            std::process::id()
        ))
    }

    #[test]
    fn sticker_hides_until_loaded_then_drops_onto_card() {
        STICKER_RUNTIME.with(|slot| slot.borrow_mut().clear());
        let ctx = egui::Context::default();
        let card = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(400.0, 243.0));
        let path = temp_sticker_path("drop");
        let _ = std::fs::remove_file(&path);
        let placements = vec![placement(&path)];

        // 文件不存在：整枚不画（没有白色边框、渐变磁贴或礼物图标占位）。
        let shapes = run_frame(&ctx, 0.0, card, &placements);
        assert!(shapes.is_empty(), "贴纸未加载时不画任何东西");

        image::RgbaImage::from_pixel(8, 8, image::Rgba([220, 40, 40, 255]))
            .save(&path)
            .expect("写入测试贴纸");

        // 落盘后第一帧：从 1.5×、全透明开始。
        let shapes = run_frame(&ctx, 0.1, card, &placements);
        assert_eq!(shapes.len(), 1);
        let (width, height, alpha) = shapes[0];
        assert!((width - 120.0).abs() < 0.5, "起始应为 1.5× 宽：{width}");
        assert!(
            (height - 72.9 * 1.5).abs() < 0.5,
            "起始应为 1.5× 高：{height}"
        );
        assert_eq!(alpha, 0, "起始必须完全透明");

        // 72%：压到 0.96×、完全不透明。
        let shapes = run_frame(&ctx, 0.1 + 0.7 * 0.72, card, &placements);
        assert_eq!(shapes.len(), 1);
        let (width, height, alpha) = shapes[0];
        assert!((width - 80.0 * 0.96).abs() < 0.5);
        assert!((height - 72.9 * 0.96).abs() < 0.5);
        assert_eq!(alpha, 255);

        // 结束：回到 1×、不透明。
        let shapes = run_frame(&ctx, 0.1 + 0.7 + 0.05, card, &placements);
        assert_eq!(shapes.len(), 1);
        let (width, height, alpha) = shapes[0];
        assert!((width - 80.0).abs() < 0.5);
        assert!((height - 72.9).abs() < 0.5);
        assert_eq!(alpha, 255);

        // 卡片消失一帧再出现：重新从 1.5× 透明开始播放。
        let _ = ctx.run_ui(input_at(1.0), |_ui| {});
        let shapes = run_frame(&ctx, 1.1, card, &placements);
        assert_eq!(shapes[0].2, 0);
        assert!((shapes[0].0 - 120.0).abs() < 0.5);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn stickers_ready_together_stagger_by_index() {
        STICKER_RUNTIME.with(|slot| slot.borrow_mut().clear());
        let ctx = egui::Context::default();
        let card = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(400.0, 243.0));
        let path = temp_sticker_path("stagger");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([40, 120, 220, 255]))
            .save(&path)
            .expect("写入测试贴纸");
        let placements = vec![placement(&path), placement(&path)];

        // 两枚同批就绪：第一枚开始播放，第二枚等 190ms 后才开始（错峰入场）。
        let shapes = run_frame(&ctx, 0.0, card, &placements);
        assert_eq!(shapes.len(), 1, "第二枚应仍处于 190ms 错峰等待中");
        let shapes = run_frame(&ctx, 0.25, card, &placements);
        assert_eq!(shapes.len(), 2, "错峰结束后两枚都要显示");

        let _ = std::fs::remove_file(&path);
    }
}
