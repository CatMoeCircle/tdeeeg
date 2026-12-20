//! 富文本媒体块：图片 / 拼贴 / 幻灯片 / 视频 / 动图 / 音频 / 语音 / 文件 / 地图 / 封套。
//!
//! 命中本模块负责的块时绘制并返回 true，否则返回 false（版式块交给 `blocks`）。
//! 数据契约见 [`crate::store::rich`]，外壳 / 说明文字 / 块状态见 [`super`]。
//!
//! # 媒体交互接线
//!
//! `ui/message/media.rs` 的 `emit_open(ctx, message_id)` 只拿消息 id，查看器再从这条消息的
//! `MessageContent` 里现算媒体列表。富文本块的媒体是 `RichBlock` 树上的节点
//! （`pageBlockPhoto` / `pageBlockVideo` / `pageBlockCollage` …），没有对应的
//! `MediaContent`，所以本模块**不调用** `emit_open`。
//!
//! 图片走专用入口 [`crate::ui::pages::message::media::MediaUiEvent::OpenRichPhoto`]
//! （`emit_open_rich_photo(message_id, file_id)` → `App::open_rich_photo`：按消息 id 用
//! `collect_rich_photos` 从块树现算播放列表，再用 file_id 定位到点中的那张）。
//! 因此 `Photo`、拼贴里的图片格、幻灯片当前页（是图片时）点击都会打开查看器；
//! spoiler 首次点击只揭遮罩，不打开。
//!
//! 语音条与文件块已接真实动作：语音发 `AudioUiEvent::ToggleRichVoice`，由 App 建 / 切
//! `MediaSession`，本模块只读 `playback::Snapshot`；文件发 `MediaActionEvent::Download` /
//! `Retry` / `OpenFile`，进度来自统一下载快照，完成态来自 `media_files` 登记表。
//!
//! 仍待补：
//! - 视频 / 动图 / 音频没有查看器支持（App 目前只收集富文本图片），点击保持纯视觉反馈
//!   （手型 + 高亮）；
//! - 若以后要做「按块路径取媒体」（
//!   `PageBlockRenderer` → `DialogMessageDelegate.OpenPageBlockMedia(blocks, kind, target)`），
//!   把事件扩成 `{ message_id, path: Vec<usize> }`，让拼贴 / 幻灯片按路径定位而不是按 file_id。
//!
//! # 视觉约定
//!
//! - 缩略图一律走 [`crate::ui::pages::message::media_cache::paint`]（纹理缓存 + avatars 下载队列），
//!   本模块不 decode、不在 draw 里做阻塞 IO；没有像素时画主题色骨架（静态，不逐帧闪烁，
//!   一条消息里可能同时有多个媒体块，闪烁骨架会让整页持续重绘）。
//! - 媒体覆盖层（黑罩角标、剧透遮罩、翻页圆点、hover 高亮）是「画面上的覆盖色」，
//!   按 `ui/message/media.rs` 的既有约定用固定黑/白 + alpha，不随主题色表走。
//! - 地图底图同理：文字 / 描边 / 定位针走 `theme::*`，地块颜色是内容色（对齐
//!   `ui/message/location.rs` 的处理：保留色相，深色主题下混回 `theme::card_bg()`）——
//!   项目没有真实地图瓦片，这里画淡色底 + 抽象街区 + 主题色定位针。
//! - 块内局部状态（折叠 / 幻灯片页码 / 剧透揭示）走 [`super::BlockCtx`] 的
//!   `flag/set_flag` / `value/set_value`，key 已按块路径隔离，同一条消息里的多个块互不影响；
//!   播放 / 下载这类会话状态由 App 下发，不在 UI 临时数据里另存一份。

use std::f32::consts::TAU;
use std::sync::Arc;

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Galley, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, Ui, Vec2,
};

use crate::store::models::AvatarPhoto;
use crate::store::rich::{
    RichAudio, RichBlock, RichCaption, RichDocument, RichMap, RichPhoto, RichVideo, RichVoice,
};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::pages::message::media_cache::{self, LoadState, Preview};
use crate::ui::pages::message::playback;
use crate::ui::pages::message::{duration_text, file_size_text};

use super::BlockCtx;

// ── 尺寸常量（对齐 spec / 换算，px 当 pt）────────────────────

/// 单块媒体圆角（任务约定 12；拼贴 / 幻灯片共用同一档视觉）。
const RADIUS: u8 = 12;
/// 单图 / 视频 / 地图的显示高度上限。
const MEDIA_MAX_H: f32 = 420.0;
/// 拼贴画布与幻灯片的整体高度上限（拼贴画布 432×432，高度上限 432）。
const FRAME_MAX_H: f32 = 432.0;
/// 拼贴格子间隙（2pt）。
const GAP: f32 = 2.0;
/// 没有宽高时的兜底比例（0×0 / file_id == 0 一律走这里，不 panic）。
const PHOTO_RATIO: f32 = 1.0;
const VIDEO_RATIO: f32 = 16.0 / 9.0;
/// 卡片行（音频 / 文件）高度、左侧图标块边长与圆角。
const ROW_H: f32 = 56.0;
const ICON_BOX: f32 = 40.0;
const CARD_RADIUS: u8 = 10;
/// 卡片行左右内距：左侧图标块与右侧控件（下载钮 / 时长）都用它，
/// 保证「离气泡的左边距 = 右边距」。
const ROW_PAD_X: f32 = 8.0;
/// 语音条高度与播放圆钮直径。
const VOICE_H: f32 = 48.0;
const VOICE_BUTTON: f32 = 32.0;

/// 媒体块分派：媒体块返回 true，其余返回 false（交给 `blocks`）。
pub fn draw(ui: &mut Ui, block: &RichBlock, ctx: &BlockCtx) -> bool {
    match block {
        RichBlock::Photo(photo) => photo_block(ui, photo, ctx),
        RichBlock::Collage { blocks, caption } => collage(ui, blocks, caption, ctx),
        RichBlock::Slideshow { blocks, caption } => slideshow(ui, blocks, caption, ctx),
        RichBlock::Video(video) | RichBlock::Animation(video) => video_block(ui, video, ctx),
        RichBlock::Audio(audio) => audio_block(ui, audio, ctx),
        RichBlock::VoiceNote(voice) => voice_block(ui, voice, ctx),
        RichBlock::Document(document) => document_block(ui, document, ctx),
        RichBlock::Map(map) => map_block(ui, map, ctx),
        // 封套只包一个块：解包后走同一条分派（深度由 store 的解析护栏兜住）。
        RichBlock::Cover(inner) => {
            super::draw_block(ui, inner.as_ref(), ctx);
            true
        }
        _ => false,
    }
}

// ── 图片 ─────────────────────────────────────────────────────────────

/// `pageBlockPhoto`：按宽高比缩进内容列（上限 420 高、圆角 12），spoiler 遮罩 + 点击揭示。
fn photo_block(ui: &mut Ui, photo: &RichPhoto, ctx: &BlockCtx) -> bool {
    let size = fit_media(
        photo.width,
        photo.height,
        ctx.width,
        MEDIA_MAX_H,
        PHOTO_RATIO,
    );
    let (slot, _) = ui.allocate_exact_size(vec2(ctx.width.max(size.x), size.y), Sense::hover());
    let rect = Rect::from_center_size(slot.center(), size);
    let response = media_response(ui, rect, ctx, "photo");
    paint_tile(ui, rect, TileRef::Photo(photo), response.hovered());
    let revealed = media_overlay(
        ui,
        ctx,
        &response,
        rect,
        CornerRadius::same(RADIUS),
        photo.spoiler,
        true,
        photo.thumb.as_ref().or(photo.full.as_ref()),
    );
    if revealed && response.clicked() {
        open_photo_viewer(ui, ctx, photo);
    }
    super::draw_caption(ui, &photo.caption, ctx);
    true
}

// ── 视频 / 动图 ──────────────────────────────────────────────────────

/// `pageBlockVideo` / `pageBlockAnimation`：封面 + 播放钮 + 时长角标 + 文件名行 + caption。
fn video_block(ui: &mut Ui, video: &RichVideo, ctx: &BlockCtx) -> bool {
    let size = fit_media(
        video.width,
        video.height,
        ctx.width,
        MEDIA_MAX_H,
        VIDEO_RATIO,
    );
    let (slot, _) = ui.allocate_exact_size(vec2(ctx.width.max(size.x), size.y), Sense::hover());
    let rect = Rect::from_center_size(slot.center(), size);
    let response = media_response(ui, rect, ctx, "video");
    paint_tile(ui, rect, TileRef::Video(video), response.hovered());
    media_overlay(
        ui,
        ctx,
        &response,
        rect,
        CornerRadius::same(RADIUS),
        video.spoiler,
        false,
        video.cover.as_ref(),
    );
    paint_meta_line(ui, &video.file_name, video.file_size, ctx.width);
    super::draw_caption(ui, &video.caption, ctx);
    true
}

// ── 拼贴 ─────────────────────────────────────────────────────────────

/// `pageBlockCollage`：内部 Photo / Video 拼贴网格排
/// （2 张并排 1:1 / 3 张左大右两小 / 4 张 2×2 / >4 张取前 4 张 + `+N`）。
fn collage(ui: &mut Ui, blocks: &[RichBlock], caption: &RichCaption, ctx: &BlockCtx) -> bool {
    let tiles: Vec<&RichBlock> = blocks
        .iter()
        .filter(|block| TileRef::from_block(block).is_some())
        .collect();
    // 保存的富消息里 `pageBlockCollage.caption` 常常是空的，说明挂在首图上
    // （docs/fixtures/saved_rich_message.json 块 0 的 `说明` 就在 photo.caption 上）。
    let caption = effective_caption(caption, blocks);
    let Some(first) = tiles.first() else {
        // 全是不可识别的子块：只保留 caption，不占画面。
        super::draw_caption(ui, caption, ctx);
        return true;
    };

    if tiles.len() == 1 {
        let Some(tile) = TileRef::from_block(first) else {
            super::draw_caption(ui, caption, ctx);
            return true;
        };
        let size = fit_media(
            tile.src_width(),
            tile.src_height(),
            ctx.width,
            MEDIA_MAX_H,
            tile.ratio(),
        );
        let (slot, _) = ui.allocate_exact_size(vec2(ctx.width.max(size.x), size.y), Sense::hover());
        let rect = Rect::from_center_size(slot.center(), size);
        let response = media_response(ui, rect, ctx, "collage-one");
        paint_tile(ui, rect, tile, response.hovered());
        let revealed = media_overlay(
            ui,
            ctx,
            &response,
            rect,
            CornerRadius::same(RADIUS),
            tile.spoiler(),
            true,
            tile.thumb(),
        );
        if revealed && response.clicked() {
            if let TileRef::Photo(photo) = tile {
                open_photo_viewer(ui, ctx, photo);
            }
        }
        super::draw_caption(ui, caption, ctx);
        return true;
    }

    let shown = tiles.len().min(4);
    let extra = tiles.len().saturating_sub(shown);
    let (cells, size) = collage_cells(shown, ctx.width);
    let (slot, _) = ui.allocate_exact_size(vec2(ctx.width.max(size.x), size.y), Sense::hover());
    // 4 张时画布按 432 收口，比内容列窄的部分水平居中。
    let origin = pos2(slot.center().x - size.x * 0.5, slot.top());
    let block_rect = Rect::from_min_size(origin, size);

    for (index, (cell, block)) in cells.iter().zip(tiles.iter()).enumerate() {
        let Some(tile) = TileRef::from_block(block) else {
            continue;
        };
        let rect = Rect::from_min_size(block_rect.min + cell.min.to_vec2(), cell.size());
        let tile_ctx = ctx.child(index);
        let response = ui
            .interact(
                rect,
                ui.scope_id().with(("rich-collage-tile", ctx.key, index)),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        let radii = cell_radii(block_rect, rect);
        paint_tile(ui, rect, tile, response.hovered());
        let revealed = media_overlay(
            ui,
            &tile_ctx,
            &response,
            rect,
            radii,
            tile.spoiler(),
            true,
            tile.thumb(),
        );
        if revealed && response.clicked() {
            if let TileRef::Photo(photo) = tile {
                open_photo_viewer(ui, &tile_ctx, photo);
            }
        }
        if index + 1 == shown && extra > 0 {
            paint_more(ui, rect, extra, radii);
        }
    }
    super::draw_caption(ui, caption, ctx);
    true
}

/// 拼贴网格（块内局部坐标）：2 张左右各半 1:1、3 张左大右两小、4 张 2×2。
///
/// 返回格子与整块尺寸；4 张时画布按 [FRAME_MAX_H] 收口（432×432），其余按内容列宽度。
fn collage_cells(count: usize, width: f32) -> (Vec<Rect>, Vec2) {
    let width = width.max(48.0);
    match count {
        2 => {
            let tile = ((width - GAP) * 0.5).floor().max(1.0);
            let cells = vec![
                Rect::from_min_size(pos2(0.0, 0.0), vec2(tile, tile)),
                Rect::from_min_size(pos2(width - tile, 0.0), vec2(tile, tile)),
            ];
            (cells, vec2(width, tile))
        }
        3 => {
            // 左大右两小：左侧 1:1 通高，右列两张平分高度。
            let left_w = ((width - GAP) * 0.62).floor().max(1.0);
            let right_w = (width - GAP - left_w).max(1.0);
            let height = left_w.min(FRAME_MAX_H);
            let half = ((height - GAP) * 0.5).floor().max(1.0);
            let cells = vec![
                Rect::from_min_size(pos2(0.0, 0.0), vec2(left_w, height)),
                Rect::from_min_size(pos2(left_w + GAP, 0.0), vec2(right_w, half)),
                Rect::from_min_size(
                    pos2(left_w + GAP, half + GAP),
                    vec2(right_w, (height - half - GAP).max(1.0)),
                ),
            ];
            (cells, vec2(width, height))
        }
        _ => {
            // 4 张（>4 张也只铺前 4 张）：2×2，画布不超过 432。
            let canvas = width.min(FRAME_MAX_H);
            let tile = ((canvas - GAP) * 0.5).floor().max(1.0);
            let total = tile * 2.0 + GAP;
            let x0 = ((width - total) * 0.5).max(0.0);
            let cells = vec![
                Rect::from_min_size(pos2(x0, 0.0), vec2(tile, tile)),
                Rect::from_min_size(pos2(x0 + tile + GAP, 0.0), vec2(tile, tile)),
                Rect::from_min_size(pos2(x0, tile + GAP), vec2(tile, tile)),
                Rect::from_min_size(pos2(x0 + tile + GAP, tile + GAP), vec2(tile, tile)),
            ];
            (cells, vec2(width, total))
        }
    }
}

/// 只有贴着整组外缘的角才圆（内部缝隙保持方角，同 `ui/message/media.rs::cell_radii`）。
fn cell_radii(block: Rect, cell: Rect) -> CornerRadius {
    const EPS: f32 = 0.75;
    let mut radii = CornerRadius::ZERO;
    let left = (cell.left() - block.left()).abs() <= EPS;
    let top = (cell.top() - block.top()).abs() <= EPS;
    let right = (cell.right() - block.right()).abs() <= EPS;
    let bottom = (cell.bottom() - block.bottom()).abs() <= EPS;
    if left && top {
        radii.nw = RADIUS;
    }
    if right && top {
        radii.ne = RADIUS;
    }
    if left && bottom {
        radii.sw = RADIUS;
    }
    if right && bottom {
        radii.se = RADIUS;
    }
    radii
}

// ── 幻灯片 ───────────────────────────────────────────────────────────

/// `pageBlockSlideshow`：单页 + hover 显示的左右箭头 + 底部圆点页码，高度上限 432。
fn slideshow(ui: &mut Ui, blocks: &[RichBlock], caption: &RichCaption, ctx: &BlockCtx) -> bool {
    let slides: Vec<&RichBlock> = blocks
        .iter()
        .filter(|block| TileRef::from_block(block).is_some())
        .collect();
    let caption = effective_caption(caption, blocks);
    if slides.is_empty() {
        super::draw_caption(ui, caption, ctx);
        return true;
    }

    let count = slides.len();
    let index = ctx.value::<usize>(ui.ctx(), "slide").unwrap_or(0) % count;
    let Some(slide) = slides.get(index) else {
        super::draw_caption(ui, caption, ctx);
        return true;
    };
    let Some(tile) = TileRef::from_block(slide) else {
        super::draw_caption(ui, caption, ctx);
        return true;
    };

    let width = ctx.width.max(48.0);
    let height = (width / tile.ratio()).min(FRAME_MAX_H).max(80.0);
    let (slot, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let rect = Rect::from_min_size(slot.min, vec2(width, height));
    let area = media_response(ui, rect, ctx, "slideshow");
    let radii = CornerRadius::same(RADIUS);

    let slide_ctx = ctx.child(index);
    paint_tile(ui, rect, tile, area.hovered());
    let revealed = media_overlay(
        ui,
        &slide_ctx,
        &area,
        rect,
        radii,
        tile.spoiler(),
        true,
        tile.thumb(),
    );

    let mut over_arrow = false;
    if revealed {
        if area.hovered() || area.is_pointer_button_down_on() {
            overlay(
                ui,
                rect,
                radii,
                with_alpha(theme::contrast_text(theme::card_bg()), 14),
            );
        }
        if count > 1 {
            let radius = 16.0;
            let left_center = pos2(rect.left() + 8.0 + radius, rect.center().y);
            let right_center = pos2(rect.right() - 8.0 - radius, rect.center().y);
            let left_rect = Rect::from_center_size(left_center, Vec2::splat(radius * 2.0));
            let right_rect = Rect::from_center_size(right_center, Vec2::splat(radius * 2.0));
            let previous = ui.interact(
                left_rect,
                ui.scope_id().with(("rich-slide-prev", ctx.key)),
                Sense::click(),
            );
            let next = ui.interact(
                right_rect,
                ui.scope_id().with(("rich-slide-next", ctx.key)),
                Sense::click(),
            );
            // 指针在箭头上时点击只翻页，不打开查看器（箭头叠在整页点击区上）。
            over_arrow = previous.hovered() || next.hovered();
            if previous.clicked() {
                ctx.set_value(ui.ctx(), "slide", (index + count - 1) % count);
            }
            if next.clicked() {
                ctx.set_value(ui.ctx(), "slide", (index + 1) % count);
            }
            // 半透明圆形底只在 hover 时出现（PipsPager / FlipView 的 paw 手势替代品）。
            if area.hovered() || previous.hovered() || next.hovered() {
                paint_arrow(
                    ui,
                    left_center,
                    radius,
                    Icon::ChevronLeft,
                    previous.hovered(),
                );
                paint_arrow(ui, right_center, radius, Icon::ChevronRight, next.hovered());
            }
            paint_dots(ui, rect, index, count);
        }
    }

    // 点图片本体打开富文本图片查看器；视频 / 动图幻灯片没有查看器支持，保持纯视觉。
    if revealed && !over_arrow && area.clicked() {
        if let TileRef::Photo(photo) = tile {
            open_photo_viewer(ui, &slide_ctx, photo);
        }
    }

    super::draw_caption(ui, caption, ctx);
    true
}

/// 翻页箭头：半透明圆底 + 白色雪佛龙（覆盖在图片上，用固定黑白，属画面覆盖色）。
fn paint_arrow(ui: &Ui, center: Pos2, radius: f32, icon: Icon, hovered: bool) {
    let alpha = if hovered { 178 } else { 112 };
    ui.painter()
        .circle_filled(center, radius, Color32::from_black_alpha(alpha));
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(center, Vec2::splat(16.0)),
        Color32::WHITE,
    );
}

/// 底部圆点页码：当前页大白点，其余半透明白点；压一层黑晕保证浅色图片上也看得清。
fn paint_dots(ui: &Ui, rect: Rect, index: usize, count: usize) {
    let count = count.min(12);
    if count < 2 {
        return;
    }
    let step = 10.0;
    let total = (count as f32 - 1.0) * step;
    let start_x = rect.center().x - total * 0.5;
    let y = rect.bottom() - 12.0;
    for dot in 0..count {
        let active = dot == index;
        let center = pos2(start_x + dot as f32 * step, y);
        let radius = if active { 3.5 } else { 2.5 };
        ui.painter()
            .circle_filled(center, radius + 1.5, Color32::from_black_alpha(70));
        let alpha = if active { 235 } else { 120 };
        ui.painter()
            .circle_filled(center, radius, Color32::from_white_alpha(alpha));
    }
}

// ── 音频 ─────────────────────────────────────────────────────────────

/// `pageBlockAudio`：左图标块 + 标题 / 表演者 + 右侧时长。数据模型没有文件名 / 大小，
/// 副行因此只放表演者（缺省时留空，不编造文案）。
fn audio_block(ui: &mut Ui, audio: &RichAudio, ctx: &BlockCtx) -> bool {
    // 行宽铺满内容列：卡片左右各自只剩气泡的 PAD_X，两边留白才会相等。
    let width = ctx.width.max(120.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, ROW_H), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let radii = CornerRadius::same(CARD_RADIUS);
    ui.painter().rect_filled(rect, radii, theme::brand_softer());
    paint_press_highlight(ui, &response, rect, radii);

    let icon_rect = Rect::from_center_size(
        pos2(rect.left() + ROW_PAD_X + ICON_BOX * 0.5, rect.center().y),
        Vec2::splat(ICON_BOX),
    );
    // 有专辑封面就画真图，没有才退回音符图标。
    if let Some(cover) = audio.cover.as_ref() {
        let preview = super::super::media_cache::paint(
            ui,
            icon_rect,
            cover.file_id,
            cover.local_path.as_deref(),
            Some(cover),
            CornerRadius::same(18),
            true,
            crate::tdlib::queue::Priority::Normal,
        );
        if !preview.painted {
            paint_icon_box(
                ui,
                icon_rect,
                Icon::Music,
                theme::brand_soft(),
                theme::brand(),
            );
        }
    } else {
        paint_icon_box(
            ui,
            icon_rect,
            Icon::Music,
            theme::brand_soft(),
            theme::brand(),
        );
    }

    // 右侧时长（固定 12pt，不参与换行）。
    let duration = ui.painter().layout_no_wrap(
        duration_text(audio.duration),
        FontId::proportional(12.0),
        theme::text_muted(),
    );
    let duration_right = rect.right() - ROW_PAD_X;
    let duration_x = duration_right - duration.size().x;
    ui.painter().galley(
        pos2(duration_x, rect.center().y - duration.size().y * 0.5),
        duration,
        theme::text_muted(),
    );

    let text_left = icon_rect.right() + 10.0;
    let text_width = (duration_x - 10.0 - text_left).max(40.0);
    let title = if audio.title.trim().is_empty() {
        crate::i18n::tr_own("音频")
    } else {
        audio.title.trim().to_owned()
    };
    let title_galley = single_line(ui, &title, 13.5, theme::text_primary(), text_width);
    ui.painter().galley(
        pos2(
            text_left,
            rect.center().y - 10.0 - title_galley.size().y * 0.5,
        ),
        title_galley,
        theme::text_primary(),
    );
    let performer = audio.performer.trim();
    if !performer.is_empty() {
        let sub_galley = single_line(ui, performer, 12.0, theme::text_muted(), text_width);
        ui.painter().galley(
            pos2(
                text_left,
                rect.center().y + 10.0 - sub_galley.size().y * 0.5,
            ),
            sub_galley,
            theme::text_muted(),
        );
    }
    super::draw_caption(ui, &audio.caption, ctx);
    true
}

// ── 语音条 ───────────────────────────────────────────────────────────

/// `pageBlockVoiceNote`：播放圆钮 + 波形 + 时长。
///
/// 点击发 [crate::ui::pages::message::file::AudioUiEvent::ToggleRichVoice]，由 App 建
/// 真实音频会话；按钮 / 波形只读 [playback::Snapshot]，没有会话时不伪造播放态。
fn voice_block(ui: &mut Ui, voice: &RichVoice, ctx: &BlockCtx) -> bool {
    let width = ctx.width.max(120.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, VOICE_H), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let radii = CornerRadius::same(CARD_RADIUS);
    ui.painter().rect_filled(rect, radii, theme::brand_softer());
    paint_press_highlight(ui, &response, rect, radii);

    let message_id = ctx.msg.id.max(0) as u64;
    let state = playback::get(ui.ctx()).filter(|state| state.matches(message_id, ctx.key));
    let (playing, progress) = state
        .map(|state| (state.playing, state.ratio()))
        .unwrap_or((false, 0.0));
    if playing {
        // 播放中录屏 / 动画跟随真实进度更新；暂停时不请求刷新。
        ui.ctx().request_repaint();
    }
    if response.clicked() {
        crate::ui::pages::message::file::emit_audio_event(
            ui.ctx(),
            crate::ui::pages::message::file::AudioUiEvent::ToggleRichVoice {
                message_id,
                source_key: ctx.key,
                file_id: voice.file_id,
            },
        );
    }

    let button_center = pos2(
        rect.left() + ROW_PAD_X + VOICE_BUTTON * 0.5,
        rect.center().y,
    );
    ui.painter()
        .circle_filled(button_center, VOICE_BUTTON * 0.5, theme::brand());
    let icon = if playing { Icon::Pause } else { Icon::Play };
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(button_center, Vec2::splat(14.0)),
        theme::on_brand(),
    );

    let duration = ui.painter().layout_no_wrap(
        duration_text(voice.duration),
        FontId::proportional(11.5),
        theme::text_muted(),
    );
    let duration_x = rect.right() - ROW_PAD_X - duration.size().x;
    ui.painter().galley(
        pos2(duration_x, rect.center().y - duration.size().y * 0.5),
        duration,
        theme::text_muted(),
    );

    let wave_left = button_center.x + VOICE_BUTTON * 0.5 + 10.0;
    let wave_width = (duration_x - 10.0 - wave_left).max(20.0);
    let wave_rect = Rect::from_min_size(
        pos2(wave_left, rect.center().y - 12.0),
        vec2(wave_width, 24.0),
    );
    let bars = wave_bars(voice, wave_width);
    paint_wave(ui, wave_rect, &bars, progress);

    super::draw_caption(ui, &voice.caption, ctx);
    true
}

/// 波形采样（0..31）：有真实波形就重采样到可见宽度，没有就按 duration 生成确定性的假波形。
/// 假波形只用于视觉，不代表真实音量（对齐 `ui/message/voice.rs` 的兜底思路）。
fn wave_bars(voice: &RichVoice, width: f32) -> Vec<u8> {
    let count = (((width + GAP) / 4.0).floor() as usize).clamp(1, 64);
    if !voice.waveform.is_empty() {
        let samples = &voice.waveform;
        return (0..count)
            .map(|index| {
                let sample = (index * samples.len()) / count;
                samples[sample.min(samples.len() - 1)].min(31)
            })
            .collect();
    }
    let phase = if voice.duration > 0 {
        voice.duration as f32
    } else {
        3.0
    };
    (0..count)
        .map(|index| {
            let t = index as f32 / count as f32;
            let low = (t * TAU * 3.0 + phase).sin() * 0.5 + 0.5;
            let high = (t * TAU * 7.0 + phase * 0.5).sin() * 0.5 + 0.5;
            (4.0 + (low * 0.7 + high * 0.3) * 26.0).round().min(31.0) as u8
        })
        .collect()
}

/// 竖条波形：2pt 条 + 2pt 间距，高度按采样值线性映射（最低 2pt，避免空条消失）。
/// 已播部分用品牌色，未播部分用混合弱色；`progress` 只来自真实播放快照。
fn paint_wave(ui: &Ui, rect: Rect, bars: &[u8], progress: f32) {
    if bars.is_empty() || rect.width() < 8.0 {
        return;
    }
    let bar = 2.0;
    let gap = 2.0;
    let total = bars.len() as f32 * bar + bars.len().saturating_sub(1) as f32 * gap;
    let mut x = rect.center().x - total * 0.5;
    let count = bars.len().max(1) as f32;
    let played_color = theme::brand();
    let pending_color = theme::blend(theme::brand(), theme::text_muted(), 0.35);
    for (index, sample) in bars.iter().enumerate() {
        let height = ((rect.height() - 4.0) * (*sample as f32 / 31.0)).max(2.0);
        let bar_rect =
            Rect::from_center_size(pos2(x + bar * 0.5, rect.center().y), vec2(bar, height));
        let played = (index as f32 / count) < progress.clamp(0.0, 1.0);
        ui.painter().rect_filled(
            bar_rect,
            CornerRadius::same(1),
            if played { played_color } else { pending_color },
        );
        x += bar + gap;
    }
}

// ── 文件 ─────────────────────────────────────────────────────────────

/// `pageBlockDocument`：图标块 + 文件名（单行省略）+ 扩展名 · 大小 + 右侧下载钮。
///
/// 文件块**不画卡片底色、不做按压 / hover 高亮**（用户要求：富文本里的文件
/// 就是图标 + 文字，没有背景）。
fn document_block(ui: &mut Ui, document: &RichDocument, ctx: &BlockCtx) -> bool {
    let width = ctx.width.max(120.0);
    let message_id = ctx.msg.id.max(0) as u64;
    let download_ui = super::super::media::download_ui_state(ui.ctx());
    let progress = download_ui
        .as_ref()
        .and_then(|state| state.progress.get(&document.file_id).copied());
    let queue_failed = download_ui
        .as_ref()
        .is_some_and(|state| state.failed.contains(&document.file_id));
    let state = effective_download_state(
        media_cache::download_state(document.file_id, document.local_path.as_deref()),
        queue_failed,
    );
    let loader_style = download_ui
        .as_ref()
        .map(|state| state.style)
        .unwrap_or_default();
    let (rect, response) = ui.allocate_exact_size(vec2(width, ROW_H), Sense::click());
    let _ = response.on_hover_cursor(CursorIcon::PointingHand);

    let icon_rect = Rect::from_center_size(
        pos2(rect.left() + ROW_PAD_X + ICON_BOX * 0.5, rect.center().y),
        Vec2::splat(ICON_BOX),
    );
    let icon = doc_icon(&document.file_name, &document.mime_type);
    // 图片类文件带缩略图时直接画缩略图（手机端文件卡片就是这样），否则画类型图标。
    let painted_thumb = document.thumb.as_ref().is_some_and(|thumb| {
        super::super::media_cache::paint(
            ui,
            icon_rect,
            thumb.file_id,
            thumb.local_path.as_deref(),
            Some(thumb),
            CornerRadius::same(18),
            true,
            crate::tdlib::queue::Priority::Normal,
        )
        .painted
    });
    if !painted_thumb {
        paint_icon_box(ui, icon_rect, icon, theme::brand_soft(), theme::brand());
    }

    // 右侧下载钮：未下载 → 入现有下载队列；失败 → 立即重试；下载中 → 通用 loader；
    // 完成 → 打开文件。按钮盒 28、图标 16 居中：把「图标右缘」钉在
    // `right - ROW_PAD_X`，和左侧图标块对称。
    let button_rect = Rect::from_center_size(
        pos2(rect.right() - ROW_PAD_X - 8.0, rect.center().y),
        Vec2::splat(28.0),
    );
    let button = ui
        .interact(
            button_rect,
            ui.scope_id().with(("rich-doc-download", ctx.key)),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    if button.hovered() {
        ui.painter()
            .circle_filled(button_rect.center(), 14.0, theme::hover_bg());
    }
    if button.clicked() {
        match state {
            LoadState::Ready => super::super::media::emit_action(
                ui.ctx(),
                super::super::media::MediaActionEvent::OpenFile {
                    message_id,
                    file_id: document.file_id,
                },
            ),
            LoadState::Failed => {
                let _ = media_cache::request(
                    ui,
                    button_rect,
                    document.file_id,
                    crate::tdlib::queue::Priority::Normal,
                );
                super::super::media::emit_action(
                    ui.ctx(),
                    super::super::media::MediaActionEvent::Retry {
                        message_id,
                        file_id: document.file_id,
                    },
                );
            }
            LoadState::Idle | LoadState::Unavailable if document.file_id > 0 => {
                let _ = media_cache::request(
                    ui,
                    button_rect,
                    document.file_id,
                    crate::tdlib::queue::Priority::Normal,
                );
                super::super::media::emit_action(
                    ui.ctx(),
                    super::super::media::MediaActionEvent::Download {
                        message_id,
                        file_id: document.file_id,
                    },
                );
            }
            _ => {}
        }
    }
    let button_icon_rect = Rect::from_center_size(button_rect.center(), Vec2::splat(16.0));
    let icon_color = if button.hovered() {
        theme::brand()
    } else {
        theme::text_muted()
    };
    if state == LoadState::Pending {
        let ratio = document_download_ratio(progress, document.file_size);
        crate::ui::components::loaders::paint(
            ui,
            crate::ui::components::loaders::from_loading_style(loader_style),
            button_icon_rect,
            icon_color,
            16.0,
            ratio,
        );
        // `updateFile` 推动进度；没有 update 时也让不定态 loader 继续转动。
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    } else {
        let icon = match state {
            LoadState::Ready => Icon::Folder,
            LoadState::Failed => Icon::RefreshCw,
            _ => Icon::Download,
        };
        icons::paint(ui, icon, button_icon_rect, icon_color);
    }
    let hint = match state {
        LoadState::Ready => crate::i18n::tr("OpenFile", "打开文件"),
        LoadState::Failed => crate::i18n::tr("Retry", "重试"),
        LoadState::Pending => crate::i18n::tr("Downloading", "下载中"),
        _ => crate::i18n::tr("Download", "下载"),
    };
    let _ = button.on_hover_text(hint);

    let text_left = icon_rect.right() + 10.0;
    let text_width = (button_rect.left() - 10.0 - text_left).max(40.0);
    let name = if document.file_name.trim().is_empty() {
        crate::i18n::tr_own("文件")
    } else {
        document.file_name.trim().to_owned()
    };
    let name_galley = single_line(ui, &name, 13.5, theme::text_primary(), text_width);
    ui.painter().galley(
        pos2(
            text_left,
            rect.center().y - 10.0 - name_galley.size().y * 0.5,
        ),
        name_galley,
        theme::text_primary(),
    );
    let meta = append_document_status(doc_meta(document), state, progress, document.file_size);
    if !meta.is_empty() {
        let meta_galley = single_line(ui, &meta, 11.5, theme::text_muted(), text_width);
        ui.painter().galley(
            pos2(
                text_left,
                rect.center().y + 10.0 - meta_galley.size().y * 0.5,
            ),
            meta_galley,
            theme::text_muted(),
        );
    }
    super::draw_caption(ui, &document.caption, ctx);
    true
}

/// 文件类型 → Lucide 图标（Lucide 没有通用 `File`，未知类型用 `FileText`）。
fn doc_icon(file_name: &str, mime_type: &str) -> Icon {
    let extension = file_name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = mime_type.to_ascii_lowercase();
    match extension.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" | "svg" => Icon::Image,
        "mp4" | "mov" | "mkv" | "webm" | "m4v" | "avi" => Icon::Film,
        "mp3" | "m4a" | "flac" | "ogg" | "wav" | "opus" => Icon::Music,
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" => Icon::Archive,
        _ if mime.starts_with("image/") => Icon::Image,
        _ if mime.starts_with("video/") => Icon::Film,
        _ if mime.starts_with("audio/") => Icon::Music,
        _ => Icon::FileText,
    }
}

/// 「扩展名 · 大小」；两者都没有时返回空串（卡片只显示文件名）。
fn doc_meta(document: &RichDocument) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some((_, extension)) = document.file_name.rsplit_once('.') {
        if !extension.is_empty() {
            parts.push(extension.to_ascii_uppercase());
        }
    }
    if document.file_size > 0 {
        parts.push(file_size_text(document.file_size));
    }
    parts.join(" · ")
}

/// 下载队列刚报失败、正在退避时，`media_cache::download_state` 还可能停在 Pending
/// （它只有本地 45 秒兜底）。队列的失败态优先级更高，先给用户一个可点的重试入口。
fn effective_download_state(state: LoadState, queue_failed: bool) -> LoadState {
    if state == LoadState::Pending && queue_failed {
        LoadState::Failed
    } else {
        state
    }
}

/// 已下载字节数 → 0..=100；总大小优先用 TDLib 回包，缺失时退回文件块自带大小。
fn document_download_percent(progress: Option<(i64, i64)>, fallback_total: i64) -> Option<u32> {
    let (downloaded, known_total) = progress?;
    let total = if known_total > 0 {
        known_total
    } else {
        fallback_total
    };
    if total <= 0 {
        return None;
    }
    let downloaded = downloaded.max(0).min(total) as u128;
    Some((downloaded * 100 / total.max(1) as u128).min(100) as u32)
}

/// 通用 loader 的确定性进度；0 与已经到 100% 但还没收到完成回包时用不定态，
/// 避免一上来就画成满环或把已完成的文件留在转圈上。
fn document_download_ratio(progress: Option<(i64, i64)>, fallback_total: i64) -> Option<f32> {
    let (downloaded, known_total) = progress?;
    let total = if known_total > 0 {
        known_total
    } else {
        fallback_total
    };
    if total <= 0 || downloaded <= 0 {
        return None;
    }
    let ratio = (downloaded as f32 / total as f32).clamp(0.0, 1.0);
    (ratio < 1.0).then_some(ratio)
}

/// 在「扩展名 · 大小」后补下载态；有真实进度时同时显示百分比。
fn append_document_status(
    mut meta: String,
    state: LoadState,
    progress: Option<(i64, i64)>,
    fallback_total: i64,
) -> String {
    let status = match state {
        LoadState::Pending => {
            let downloading = crate::i18n::tr("Downloading", "下载中");
            match document_download_percent(progress, fallback_total) {
                Some(percent) => format!("{downloading} {percent}%"),
                None => downloading,
            }
        }
        LoadState::Ready => crate::i18n::tr("Downloaded", "已下载"),
        LoadState::Failed => crate::i18n::tr("DownloadFailed", "下载失败"),
        LoadState::Idle | LoadState::Unavailable => return meta,
    };
    if !meta.is_empty() {
        meta.push_str(" · ");
    }
    meta.push_str(&status);
    meta
}

// ── 地图 ─────────────────────────────────────────────────────────────

/// `pageBlockMap`：真实 TDLib 地图缩略图（`getMapThumbnailFile`）+ 居中定位针 + caption。
///
/// - 显示尺寸按块的 `width`/`height` fit 进 320×200，且**从不放大**（`:346` 的
/// 画成 560×373，比 大一截
/// - 缩略图请求 `zoom` 夹 13..20、像素最长边 `320 × scale`（`:356`）；
/// - 缩略图没到就画占位底色，不画「想象出来的街区示意图」；
/// - 点击打开微软 Bing 地图（`sp=point` 在坐标上落图钉，见 `data::maps`）。
fn map_block(ui: &mut Ui, map: &RichMap, ctx: &BlockCtx) -> bool {
    let shown = super::super::map_view::show(super::super::map_view::MapSpec {
        ui,
        width: ctx.width,
        latitude: map.latitude,
        longitude: map.longitude,
        zoom: map.zoom,
        src_width: map.width,
        src_height: map.height,
        pin: super::super::map_view::PinKind::Dot,
        id_salt: ("rich-map", ctx.key),
    });
    if shown.response.clicked() {
        super::super::map_view::open_in_maps(ui.ctx(), map.latitude, map.longitude);
    }
    super::draw_caption(ui, &map.caption, ctx);
    true
}

// ── 媒体块公共绘制 ───────────────────────────────────────────────────

/// 一个媒体块的画面引用（图片 / 视频 / 动图共用拼贴与幻灯片的排布）。
#[derive(Clone, Copy)]
enum TileRef<'a> {
    Photo(&'a RichPhoto),
    Video(&'a RichVideo),
}

impl<'a> TileRef<'a> {
    fn from_block(block: &'a RichBlock) -> Option<Self> {
        match block {
            RichBlock::Photo(photo) => Some(Self::Photo(photo)),
            RichBlock::Video(video) | RichBlock::Animation(video) => Some(Self::Video(video)),
            _ => None,
        }
    }

    fn src_width(self) -> i32 {
        match self {
            Self::Photo(photo) => photo.width,
            Self::Video(video) => video.width,
        }
    }

    fn src_height(self) -> i32 {
        match self {
            Self::Photo(photo) => photo.height,
            Self::Video(video) => video.height,
        }
    }

    /// 剧透遮罩用的低清底图（和 paint_tile 的选图顺序一致）。
    fn thumb(self) -> Option<&'a AvatarPhoto> {
        match self {
            Self::Photo(photo) => photo.thumb.as_ref().or(photo.full.as_ref()),
            Self::Video(video) => video.cover.as_ref(),
        }
    }

    fn spoiler(self) -> bool {
        match self {
            Self::Photo(photo) => photo.spoiler,
            Self::Video(video) => video.spoiler,
        }
    }

    /// 宽高比；没有尺寸时按块类型兜底（图片 1:1、视频 16:9）。
    fn ratio(self) -> f32 {
        let (width, height) = (self.src_width(), self.src_height());
        if width > 0 && height > 0 {
            (width as f32 / height as f32).clamp(0.1, 10.0)
        } else if matches!(self, Self::Video(_)) {
            VIDEO_RATIO
        } else {
            PHOTO_RATIO
        }
    }
}

/// 画一块媒体的画面（真实缩略图 / 骨架 + 播放钮 + 时长、GIF 角标），不含 caption。
fn paint_tile(ui: &Ui, rect: Rect, tile: TileRef<'_>, hovered: bool) {
    if rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }
    let compact = rect.width().min(rect.height()) < 160.0;
    let radii = CornerRadius::same(if compact { 10 } else { RADIUS });
    match tile {
        TileRef::Photo(photo) => {
            // 缩略图档优先；没有缩略图时退到大图档，别让整块空着。
            let source = photo.thumb.as_ref().or(photo.full.as_ref());
            let preview = paint_thumb(ui, rect, source, radii, true);
            if !preview.painted {
                paint_skeleton(ui, rect, radii, fallback_icon(preview.state, Icon::Image));
            }
        }
        TileRef::Video(video) => {
            let preview = paint_thumb(ui, rect, video.cover.as_ref(), radii, false);
            if !preview.painted {
                paint_skeleton(ui, rect, radii, fallback_icon(preview.state, Icon::Video));
            }
            if video.animation {
                // 动图没有时长角标（GIF 循环播放），用左上角 GIF 胶囊代替。
                if preview.painted && rect.width() >= 44.0 && rect.height() >= 28.0 {
                    badge(
                        ui,
                        rect.left_top() + vec2(6.0, 6.0),
                        Align2::LEFT_TOP,
                        "GIF",
                    );
                }
            } else {
                paint_play(ui, rect, hovered);
                if video.duration > 0 && rect.width() >= 56.0 && rect.height() >= 34.0 {
                    badge(
                        ui,
                        rect.right_bottom() - vec2(6.0, 6.0),
                        Align2::RIGHT_BOTTOM,
                        &duration_text(video.duration),
                    );
                }
            }
        }
    }
}

/// 统一缩略图绘制入口：所有像素都从 `media_cache` 来（缓存纹理 + 下载请求），本模块不 decode。
fn paint_thumb(
    ui: &Ui,
    rect: Rect,
    photo: Option<&AvatarPhoto>,
    radii: CornerRadius,
    allow_full: bool,
) -> Preview {
    let file_id = photo.map(|photo| photo.file_id).unwrap_or(0);
    let local_path = photo.and_then(|photo| photo.local_path.as_deref());
    media_cache::paint(
        ui,
        rect,
        file_id,
        local_path,
        photo,
        radii,
        allow_full,
        crate::tdlib::queue::Priority::High,
    )
}

/// 还没有像素时画骨架：卡片底 + 1pt 描边 + 居中类型图标（静态，不逐帧闪烁）。
fn paint_skeleton(ui: &Ui, rect: Rect, radii: CornerRadius, icon: Icon) {
    if rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }
    let painter = ui.painter();
    painter.rect_filled(rect, radii, theme::card_bg());
    painter.rect_stroke(
        rect,
        radii,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let side = (rect.width().min(rect.height()) * 0.18).clamp(14.0, 28.0);
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(side)),
        with_alpha(theme::text_muted(), 150),
    );
}

/// 失败态用警告图标代替类型图标，避免「一直在加载」的错觉。
fn fallback_icon(state: LoadState, icon: Icon) -> Icon {
    if state == LoadState::Failed {
        Icon::AlertTriangle
    } else {
        icon
    }
}

/// 剧透遮罩 + hover / 按压高亮（纯视觉，不发事件）。返回当前是否已完全揭示。
///
/// 剧透状态按块（或子格）存在统一的会话级揭示表里（key = 稳定块 key），
/// 点一次从中央向外扩散揭开，之后整个对话会话期间保持揭示；重新进入对话才复位。
fn media_overlay(
    ui: &Ui,
    ctx: &BlockCtx,
    response: &egui::Response,
    rect: Rect,
    radii: CornerRadius,
    spoiler: bool,
    hover_highlight: bool,
    photo: Option<&AvatarPhoto>,
) -> bool {
    if spoiler {
        let now = ui.input(|input| input.time);
        let key = egui::Id::unique(("rich-media-spoiler", ctx.key));
        match crate::ui::components::spoiler::reveal_phase(ui.ctx(), key, now) {
            crate::ui::components::spoiler::RevealPhase::Hidden => {
                paint_spoiler(
                    ui,
                    rect,
                    radii,
                    response.hovered(),
                    now,
                    photo,
                    ctx.key,
                    0.0,
                );
                if response.clicked() {
                    crate::ui::components::spoiler::reveal(ui.ctx(), key, now);
                }
                return false;
            }
            crate::ui::components::spoiler::RevealPhase::Revealing(progress) => {
                paint_spoiler(ui, rect, radii, false, now, photo, ctx.key, progress);
                return false;
            }
            crate::ui::components::spoiler::RevealPhase::Revealed => {}
        }
    }
    // 视频块不要 hover / 按压的底色（用户要求：视频就只有画面本身）。
    if !hover_highlight {
        return true;
    }
    if response.is_pointer_button_down_on() {
        overlay(
            ui,
            rect,
            radii,
            with_alpha(theme::contrast_text(theme::card_bg()), 30),
        );
    } else if response.hovered() {
        overlay(
            ui,
            rect,
            radii,
            with_alpha(theme::contrast_text(theme::card_bg()), 14),
        );
    }
    true
}

/// 图片块点击：打开富文本图片查看器（[`crate::ui::pages::message::media::MediaUiEvent::OpenRichPhoto`]）。
///
/// 富文本块没有对应的 `MediaContent`，走不了消息级 `emit_open`；App 侧
/// `App::open_rich_photo` 会按消息 id 用 `collect_rich_photos` 从块树现算播放列表，
/// 这里只传 file_id 定位用户点中的那张。
fn open_photo_viewer(ui: &Ui, ctx: &BlockCtx, photo: &RichPhoto) {
    // 与 `App` 侧 `RichPhotoEntry::primary_file_id` 保持一致：优先大图档，其次缩略图档。
    let file_id = photo
        .full
        .as_ref()
        .map(|full| full.file_id)
        .filter(|file_id| *file_id > 0)
        .or_else(|| {
            photo
                .thumb
                .as_ref()
                .map(|thumb| thumb.file_id)
                .filter(|file_id| *file_id > 0)
        })
        .unwrap_or(0);
    if file_id <= 0 {
        return;
    }
    crate::ui::pages::message::media::emit_open_rich_photo(
        ui.ctx(),
        ctx.msg.id.max(0) as u64,
        file_id,
    );
}

/// 卡片行（音频 / 文件 / 语音）的按压 / hover 高亮。
fn paint_press_highlight(ui: &Ui, response: &egui::Response, rect: Rect, radii: CornerRadius) {
    if response.is_pointer_button_down_on() {
        overlay(ui, rect, radii, with_alpha(theme::hover_bg(), 160));
    } else if response.hovered() {
        overlay(ui, rect, radii, with_alpha(theme::hover_bg(), 90));
    }
}

/// 剧透遮罩：统一走 `components::spoiler`（模糊底图 + 0x54 黑底 + 粒子）。
///
/// 富文本块暂时没有把 `AvatarPhoto` 传进来，退化到中性深灰底（不露清晰内容）。
fn paint_spoiler(
    ui: &Ui,
    rect: Rect,
    radii: CornerRadius,
    hovered: bool,
    now: f64,
    photo: Option<&crate::store::models::AvatarPhoto>,
    seed: u64,
    progress: f32,
) {
    crate::ui::components::spoiler::paint_media_reveal(ui, rect, radii, now, photo, seed, progress);
    if hovered && progress <= 0.0 {
        ui.painter()
            .rect_filled(rect, radii, Color32::from_white_alpha(10));
    }
}

/// 视频播放钮：半透明黑圆 + 实心白三角（形状对齐 `ui/message/media.rs::paint_play`）。
fn paint_play(ui: &Ui, rect: Rect, hovered: bool) {
    let min_side = rect.width().min(rect.height());
    if min_side < 28.0 {
        return;
    }
    let radius = (min_side * 0.11).clamp(15.0, 26.0);
    let alpha = if hovered { 178 } else { 128 };
    ui.painter()
        .circle_filled(rect.center(), radius, Color32::from_black_alpha(alpha));
    let s = radius * 0.52;
    let center = rect.center() + vec2(radius * 0.06, 0.0);
    ui.painter().add(Shape::convex_polygon(
        vec![
            center + vec2(-s * 0.62, -s),
            center + vec2(-s * 0.62, s),
            center + vec2(s, 0.0),
        ],
        Color32::WHITE,
        Stroke::NONE,
    ));
}

/// 小角标（时长 / GIF / +N 之外的文字）：黑底白字、10pt、圆角 4。
fn badge(ui: &Ui, anchor: Pos2, align: Align2, text: &str) -> Rect {
    let color = Color32::WHITE;
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(10.0), color);
    let pad = vec2(6.0, 2.0);
    let rect = align.anchor_size(anchor, galley.size() + pad * 2.0);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(4), Color32::from_black_alpha(160));
    ui.painter().galley(rect.min + pad, galley, color);
    rect
}

/// 拼贴超过 4 张：最后一格压暗并标 `+N`。
fn paint_more(ui: &Ui, rect: Rect, extra: usize, radii: CornerRadius) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    ui.painter()
        .rect_filled(rect, radii, Color32::from_black_alpha(150));
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        format!("+{extra}"),
        FontId::proportional(18.0),
        Color32::WHITE,
    );
}

/// 半透明纯色覆盖层（hover / 按压 / 闪光）：圆角与格子一致。
fn overlay(ui: &Ui, rect: Rect, radii: CornerRadius, color: Color32) {
    if color.a() == 0 {
        return;
    }
    ui.painter().rect_filled(rect, radii, color);
}

/// 给颜色加 alpha（`theme::blend` 会丢掉 alpha，覆盖层要自己带上）。
fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

/// 卡片左侧圆角图标块（音频 / 文件共用）。
fn paint_icon_box(ui: &Ui, rect: Rect, icon: Icon, background: Color32, foreground: Color32) {
    ui.painter()
        .rect_filled(rect, CornerRadius::same(10), background);
    let side = (rect.width().min(rect.height()) * 0.5).clamp(14.0, 22.0);
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(side)),
        foreground,
    );
}

/// 单行文本（超出用省略号）：给文件名 / 标题这类必须单行的位置用。
fn single_line(ui: &Ui, text: &str, size: f32, color: Color32, max_width: f32) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::text::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max_width.max(1.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
        ..Default::default()
    };
    ui.painter().layout_job(job)
}

/// 视频下方的一行文件信息（文件名 · 大小，`theme::text_muted` 12pt）。
fn paint_meta_line(ui: &mut Ui, name: &str, size: i64, width: f32) {
    let mut parts: Vec<String> = Vec::new();
    if !name.trim().is_empty() {
        parts.push(name.trim().to_owned());
    }
    if size > 0 {
        parts.push(file_size_text(size));
    }
    if parts.is_empty() {
        return;
    }
    let text = parts.join(" · ");
    ui.add_space(3.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
    let galley = single_line(ui, &text, 12.0, theme::text_muted(), width);
    let color = theme::text_muted();
    ui.painter().galley(
        pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
}

// ── 尺寸 / 状态辅助 ──────────────────────────────────────────────────

/// 等比缩放进 `max_w × max_h`：宽度优先（媒体上缘对齐内容列），没有宽高时按兜底比例；
/// 小图不放大（与 `ui/message/media.rs::fit_size` 的约定一致）。
fn fit_media(src_w: i32, src_h: i32, max_w: f32, max_h: f32, fallback_ratio: f32) -> Vec2 {
    let max_w = max_w.max(48.0);
    let ratio = if src_w > 0 && src_h > 0 {
        (src_w as f32 / src_h as f32).clamp(0.1, 10.0)
    } else {
        fallback_ratio
    };
    let mut width = max_w;
    let mut height = (width / ratio).round().max(1.0);
    if height > max_h {
        height = max_h;
        width = (height * ratio).round().max(1.0);
    }
    if src_w > 0 && width > src_w as f32 {
        width = src_w as f32;
        height = (width / ratio).round().max(1.0);
    }
    vec2(width, height)
}

/// 内容列里居中的媒体交互区：整行先占位（避免左右布局里 available_width 被吃掉），
/// 再在居中的图片矩形上挂点击。
fn media_response(ui: &mut Ui, rect: Rect, ctx: &BlockCtx, name: &'static str) -> egui::Response {
    ui.interact(rect, ui.scope_id().with((name, ctx.key)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
}

/// 容器块（拼贴 / 幻灯片）的说明文字：自身 caption 为空时退到首个子块的 caption。
///
/// 保存的富消息里 `pageBlockCollage` 常把说明挂在首图上（`docs/fixtures/saved_rich_message.json`
/// 块 0 的 `说明`），再由子内容兜底。
fn effective_caption<'a>(caption: &'a RichCaption, blocks: &'a [RichBlock]) -> &'a RichCaption {
    if !caption.is_empty() {
        return caption;
    }
    for block in blocks {
        match block {
            RichBlock::Photo(photo) if !photo.caption.is_empty() => return &photo.caption,
            RichBlock::Video(video) | RichBlock::Animation(video) if !video.caption.is_empty() => {
                return &video.caption;
            }
            _ => {}
        }
    }
    caption
}

#[cfg(test)]
mod tests {
    //! 无头冒烟：地图块走真实缩略图路径（首帧没有 file id → 占位底色 + 登记请求）。
    //!
    //! 视觉（圆角 / 针形 / 底色）不做断言——那要靠截图验收；这里守的是
    //! 「请求参数」这条纯逻辑。

    use super::*;
    use crate::store::rich::{RichBlock, RichMap};
    use crate::ui::pages::message::map_view;

    /// 跑一帧地图块，返回本帧登记的请求。`reset_first` 为 false 时保留去重表，
    /// 用来验证「同一块不会每帧重复请求」。
    fn draw_map_block(width: f32, reset_first: bool) -> Vec<map_view::MapRequest> {
        if reset_first {
            // 同一测试里可能多次调用：清去重表，避免上一帧的「已请求」挡住这一帧。
            map_view::reset();
        }
        let msg = crate::store::models::MessageView::default();
        let ctx = BlockCtx {
            msg: &msg,
            key: 3,
            depth: 0,
            rtl: false,
            width,
            bleed: true,
        };
        let map = RichMap {
            latitude: 26.346691,
            longitude: -81.45378,
            zoom: 15,
            width: 800,
            height: 533,
            caption: Default::default(),
        };
        let context = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(width + 40.0, 600.0),
        ));
        let mut requests = Vec::new();
        let mut output = context.run_ui(raw, |ui| {
            let block = RichBlock::Map(map.clone());
            assert!(super::draw(ui, &block, &ctx), "地图块应由媒体模块认领");
            requests = map_view::take_requests(ui.ctx());
        });
        // 无头跑一帧：纹理增量没有 back-end 消费，必须显式丢弃（epaint 的 Drop 会 panic）。
        output.textures_delta.clear();
        requests
    }

    #[test]
    fn map_block_requests_a_thumbnail_for_the_full_width() {
        let requests = draw_map_block(560.0, true);
        assert_eq!(requests.len(), 1, "首帧应登记一条地图请求");
        let request = &requests[0];
        // zoom 落在 getMapThumbnailFile 的 13..20 区间内，且原样透传块上的 15。
        assert_eq!(request.zoom, 15);
        // 地图块铺满内容列
        // 所以按 560 宽请求 —— 不再被 320 上限锁住、留出白边。
        assert_eq!(request.width, 560, "应铺满内容列宽度");
        // 800×533 的比例：560 / (800/533) ≈ 373（高度夹到 MAX_H=420 以内）。
        assert!(
            (request.height as f32 - 560.0 * 533.0 / 800.0).abs() < 2.0,
            "实际 {}",
            request.height
        );
        assert!((1..=3).contains(&request.scale), "scale 应在 1..3");
        // 请求像素（缩放前）× scale 不能超过 TDLib 的 1024 上限。
        assert!(
            request.width * request.scale <= 1024,
            "物理像素 {} 超过上限",
            request.width * request.scale
        );
        map_view::reset();
    }

    #[test]
    fn map_block_request_is_deduplicated_across_frames() {
        // 第一帧登记请求；第二帧同一 key 已请求过，不应重复登记。
        let first = draw_map_block(560.0, true);
        assert_eq!(first.len(), 1);
        let second = draw_map_block(560.0, false);
        assert!(second.is_empty(), "同一块不应每帧重复请求：{second:?}");
        map_view::reset();
    }

    /// 文件 / 音频行必须**铺满内容列**：左右到气泡的留白相等。
    ///
    /// 140pt 空白，看起来就是「左边贴着、右边空一大截」。
    #[test]
    fn media_rows_fill_the_content_column() {
        const W: f32 = 520.0;
        let msg = crate::store::models::MessageView::default();
        let ctx = BlockCtx {
            msg: &msg,
            key: 9,
            depth: 0,
            rtl: false,
            width: W,
            bleed: false,
        };
        let audio = RichBlock::Audio(RichAudio {
            title: "Never ending".to_owned(),
            performer: "HFHW".to_owned(),
            duration: 124,
            ..Default::default()
        });
        let document = RichBlock::Document(RichDocument {
            file_name: "6a7c7ed3c42fbuD2.jpg".to_owned(),
            mime_type: "image/jpeg".to_owned(),
            file_size: 143_872,
            ..Default::default()
        });

        for block in [audio, document] {
            let context = egui::Context::default();
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, 400.0)));
            let mut width = 0.0;
            let mut output = context.run_ui(raw, |ui| {
                ui.set_width(W);
                assert!(super::draw(ui, &block, &ctx), "媒体块应由本模块认领");
                width = ui.min_rect().width();
            });
            output.textures_delta.clear();
            assert!(
                (width - W).abs() < 1.5,
                "{block:?} 应铺满内容列：行宽 {width}，内容列 {W}"
            );
        }
    }
}
