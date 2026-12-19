//! 贴纸 / 动图表情（messageSticker）+ 骰子（messageDice）：都是无气泡独立消息。
//!
//! - 贴纸：TGS 走 lottie-player（进入视口播一遍、播完停末帧，滚回来重播）；
//!   动画 WebP 在视口内无限循环；WebM 走进程内 FFmpeg（预解码图集，在视口内无限循环），
//!   没有 libvpx-vp9 或解不出来时退回 TDLib 缩略图；JPEG/PNG 等静态图走媒体缓存。
//!   真实预览不可用时统一显示闪烁轮廓 / 正方形骨架。
//! - 骰子：160pt TGS；老虎机由 dice 运行时合成静态背景、合并三卷轴和拉杆。
//! 文件未落盘时显示 TDLib 轮廓 / 闪烁骨架并排队下载
//!
//! 骰子 emoji 只用于点击说明，真实动画不可用时不再用 emoji + 点数占位。
//!
//! 契约见 ui/message/mod.rs 模块文档：命中本部件负责的类型时绘制并返回 true。

use eframe::egui::{self, Color32, CornerRadius, CursorIcon, Rect, Ui, Vec2};

use crate::store::message::{DiceItem, DiceState, MessageContent, MessageView, StickerItem};
use crate::theme;

/// 贴纸最长边上限（贴纸显示尺寸 160，等比缩放、不裁剪）。
const STICKER_MAX: f32 = 160.0;
/// 骰子 TGS 显示边长：与贴纸同档 160；老虎机的三卷轴、背景和拉杆
/// 都按这个正方形合成。
const DICE_BOX: f32 = STICKER_MAX;

pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    match &msg.content {
        MessageContent::Sticker(item) => {
            sticker(ui, msg, item);
            true
        }
        MessageContent::Dice(item) => {
            dice(ui, msg, item);
            true
        }
        _ => false,
    }
}

/// messageSticker：TGS 走现有 lottie-player；静态 WebP / 未知格式走媒体缓存；
/// 下载未完成时优先显示 TDLib 缩略图，再退回闪烁轮廓 / 正方形骨架。
fn sticker(ui: &mut Ui, msg: &MessageView, item: &StickerItem) {
    use super::media::{
        download_state, emit_action, emit_open, paint, request, resolve_local, LoadState,
        MediaActionEvent,
    };
    use crate::store::message::StickerFormat;

    let size = sticker_size(item);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    // 父级消息列表用这个矩形把时间 / 观看数胶囊叠到贴纸右下角。
    ui.ctx()
        .data_mut(|data| data.insert_temp(super::media_rect_id(msg.id), rect));
    let path = resolve_local(item.file_id, item.local_path.as_deref());
    let mut painted = false;

    if let Some(path) = path.as_deref() {
        match item.format {
            StickerFormat::Tgs => painted = paint_tgs(ui, rect, path),
            StickerFormat::Webp | StickerFormat::Unknown => {
                // 动画 WebP（Telegram 绝大多数贴纸）按帧时间戳播放；静态 WebP /
                // 其他格式返回 false，继续走静态媒体缓存（首帧缩略图）路径。
                painted = crate::ui::components::sticker::paint_animated_webp(ui, path, rect);
                if !painted {
                    let preview = paint(
                        ui,
                        rect,
                        item.file_id,
                        Some(path),
                        item.thumbnail.as_ref(),
                        CornerRadius::ZERO,
                        item.format != StickerFormat::Webp,
                        crate::tdlib::queue::Priority::Normal,
                    );
                    painted = preview.painted;
                }
            }
            // WebM 视频贴纸：进程内 FFmpeg 预解码图集（画布上限随平台：桌面 512 / Android 256），
            // 在视口内无限循环、离屏暂停；解不出来返回 false，继续走缩略图兜底。
            StickerFormat::Webm => {
                painted =
                    crate::tdlib::media::sticker_video::paint(ui, path, rect, egui::Color32::WHITE);
            }
        }
    }

    if !painted {
        if let Some(thumbnail) = item.thumbnail.as_ref() {
            let preview = paint(
                ui,
                rect,
                item.file_id,
                item.local_path.as_deref(),
                Some(thumbnail),
                CornerRadius::ZERO,
                false,
                crate::tdlib::queue::Priority::Normal,
            );
            painted = preview.painted;
        }
    }

    // WebM 贴纸本体也要下：能播就播，播不了（链接的 FFmpeg 没有 libvpx-vp9）才停在缩略图，
    // 免得白下一份几 MB 的视频。动画 WebP 已由 paint_animated_webp 负责。
    let wants_body = !matches!(item.format, StickerFormat::Webp | StickerFormat::Webm)
        || (item.format == StickerFormat::Webm && crate::tdlib::media::sticker_video::supported());
    if !painted && wants_body {
        // Reuse the avatar queue for the full sticker file. Once updateFile
        // registers a completed path, the next frame switches to TGS/static image.
        let preview = paint(
            ui,
            rect,
            item.file_id,
            item.local_path.as_deref(),
            None,
            CornerRadius::ZERO,
            true,
            crate::tdlib::queue::Priority::Normal,
        );
        painted = preview.painted;
    }

    if !painted {
        crate::ui::components::sticker::paint_placeholder(ui, rect, Some(item.file_id));
    }

    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(12),
            with_alpha(theme::brand(), 0.04),
        );
    }
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let clicked = response.clicked();
    let set_name = item.set_name.trim();
    if !set_name.is_empty() {
        let _ = response.on_hover_text(set_name);
    }
    if clicked {
        let state = download_state(item.file_id, item.local_path.as_deref());
        if state == LoadState::Failed {
            let _ = request(
                ui,
                rect,
                item.file_id,
                crate::tdlib::queue::Priority::Normal,
            );
            emit_action(
                ui.ctx(),
                MediaActionEvent::Retry {
                    message_id: msg.id.max(0) as u64,
                    file_id: item.file_id,
                },
            );
        } else {
            emit_open(ui.ctx(), msg.id.max(0) as u64);
            emit_action(
                ui.ctx(),
                MediaActionEvent::OpenSticker {
                    message_id: msg.id.max(0) as u64,
                    set_id: item.set_id,
                },
            );
        }
        ui.ctx().request_repaint();
    }
}

/// TGS 运行时按正方形绘制；把孩子 Ui 限制在贴纸矩形中央，保持消息布局尺寸不变。
///
/// 生命周期是「进入视口播一遍」（[crate::ui::components::sticker::asset_enter_once]），
/// 不是对话框插图的无限循环：这是 TGS 贴纸与 WebM / 动画 WebP 贴纸的规则差异。
fn paint_tgs(ui: &mut Ui, rect: Rect, path: &std::path::Path) -> bool {
    // Missing message assets fall back through the file-id-aware outline placeholder.
    if !path.is_file() {
        return false;
    }
    let side = rect.width().min(rect.height()).max(16.0);
    let square = Rect::from_center_size(rect.center(), Vec2::splat(side));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(square)
            .layout(egui::Layout::left_to_right(egui::Align::Min)),
    );
    // TGS 贴纸规则：进入视口只播一遍、播完停在末帧；滚出视口再进入重播。
    crate::ui::components::sticker::asset_enter_once(&mut child, &path.to_string_lossy(), side)
}

/// 贴纸显示尺寸：按 width/height 等比缩放到最长边 160；尺寸缺失时按正方形。
fn sticker_size(item: &StickerItem) -> Vec2 {
    let (w, h) = (item.width.max(0) as f32, item.height.max(0) as f32);
    if w <= 0.0 || h <= 0.0 {
        return Vec2::splat(STICKER_MAX);
    }
    let scale = STICKER_MAX / w.max(h);
    Vec2::new((w * scale).max(24.0), (h * scale).max(24.0))
}

/// messageDice：TGS 动画原样播放；老虎机由 dice 运行时叠背景、三卷轴和拉杆。
///
/// 结果已经播过的历史骰子停在末帧；正在掷的循环，结果到达后在循环边界切换。
fn dice(ui: &mut Ui, msg: &MessageView, item: &DiceItem) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(DICE_BOX), egui::Sense::click());
    let painted = super::dice::DICE_RUNTIME.with(|runtime| {
        runtime.borrow_mut().paint(
            ui,
            msg.id as u64,
            rect,
            item,
            msg.generated_content_unread,
            msg.outgoing,
        )
    });

    if ui.is_rect_visible(rect) {
        // 初态已经能播时也要继续要终态文件，否则老虎机会一直循环初态。
        let mut missing = Vec::new();
        super::dice::missing_files(item, &mut missing);
        missing.sort_unstable();
        missing.dedup();
        for file_id in missing {
            crate::ui::components::avatars::request_download(
                file_id,
                crate::tdlib::queue::Priority::High,
            );
        }
    }
    if !painted {
        crate::ui::components::sticker::paint_placeholder(ui, rect, dice_outline(item));
    }

    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if response.clicked() {
        crate::ui::components::toast::info(dice_info_text(item));
    }
}

/// 普通骰子有 TDLib 轮廓可以画；老虎机是 5 个文件，没有能代表整张图的轮廓。
fn dice_outline(item: &DiceItem) -> Option<i32> {
    match item
        .initial_state
        .as_ref()
        .or(item.final_state.as_ref())
        .filter(|state| matches!(state, DiceState::Regular(_)))
    {
        Some(DiceState::Regular(sticker)) if sticker.file_id > 0 => Some(sticker.file_id),
        _ => None,
    }
}

/// 点击骰子的提示，文案和 key DiceContent。
fn dice_info_text(item: &DiceItem) -> String {
    let emoji = if item.emoji.trim().is_empty() {
        "🎲"
    } else {
        item.emoji.trim()
    };
    let (key, fallback) = match emoji {
        "🎲" => ("DiceInfo2", "发送 🎲 表情即可掷骰子。"),
        "🎯" => ("DartInfo", "发送 🎯 表情试试运气。"),
        _ => ("DiceEmojiInfo", "发送 {0} 表情试试运气。"),
    };
    crate::i18n::tr(key, fallback)
        .replace("{0}", emoji)
        .replace(":dice:", "🎲")
        .replace(":dart:", "🎯")
        .replace("**", "")
}

/// 主题色的半透明变体（贴纸悬停提亮）。
fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    let a = (a as f32 * alpha.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticker_size_scales_long_edge_to_160() {
        let wide = StickerItem {
            width: 512,
            height: 256,
            ..StickerItem::default()
        };
        assert_eq!(sticker_size(&wide), Vec2::new(160.0, 80.0));

        let tall = StickerItem {
            width: 256,
            height: 512,
            ..StickerItem::default()
        };
        assert_eq!(sticker_size(&tall), Vec2::new(80.0, 160.0));

        let square = StickerItem {
            width: 300,
            height: 300,
            ..StickerItem::default()
        };
        let square = sticker_size(&square);
        assert!(
            (square.x - STICKER_MAX).abs() < 0.01 && (square.y - STICKER_MAX).abs() < 0.01,
            "square sticker size: {square:?}"
        );

        // 缺尺寸兜底正方形
        assert_eq!(
            sticker_size(&StickerItem::default()),
            Vec2::splat(STICKER_MAX)
        );
    }

    #[test]
    fn missing_tgs_asset_falls_back_without_panicking() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(64.0, 64.0));
                assert!(!paint_tgs(ui, rect, std::path::Path::new("missing.tgs")));
            });
        });
        output.textures_delta.clear();
    }
}
