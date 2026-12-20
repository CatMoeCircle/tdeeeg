//! 媒体消息（图片 / 视频 / 动图 / 动态 / 付费媒体）：单条媒体 + 相册宫格 + caption。
//!
//! 契约见 ui/message/mod.rs 模块文档：命中本部件负责的类型时绘制并返回 true，
//! 否则不绘制任何东西、返回 false。
//!
//! 真实缩略图 / 本地图片预览由 media_cache 提供：后台解码、保留宽高比、圆角纹理，
//! 并通过现有 avatars 下载队列懒加载 TDLib 文件。渐变只作为尚无像素时的占位底。
//! 视频 / 圆视频的播放仍走 App 的 GStreamer 会话；本模块只负责封面、进度快照与点击事件。

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Mesh, Pos2, Rect, Sense, Shape,
    Stroke, Ui, Vec2,
};

use crate::store::message::{
    MediaContent, MediaType, MessageContent, MessageView, Shape as MessageShape, TextContent,
    TextEntity,
};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::rounded_image;

use std::collections::HashMap;

use super::{
    duration_text, file_size_text, BUBBLE_MAX, BUBBLE_MEDIA_INSET_X, BUBBLE_RADIUS,
    BUBBLE_TEXT_PAD_X,
};

pub use super::media_cache::{
    download_state, invalidate, paint, request, resolve_local, Fit, LoadState, Preview,
};

/// 消息媒体下载快照的 egui 临时数据 id。
const DOWNLOAD_STATE_KEY: &str = "tdeeeg-media-download-state";

/// App 每帧写入的消息媒体下载快照（视频 / 文件格子共用，UI 层只读）。
///
/// - `progress`：排队 + 下载中的文件 → (已下载字节, 总字节)，视频左上角卡片据此
///   显示「0 KB/242.4 MB」；
/// - `style`：设置 → 外观 → 加载指示器，卡片里的进度指示器走同一个通用 loader。
#[derive(Clone, Default)]
pub struct DownloadUiState {
    pub progress: HashMap<i32, (i64, i64)>,
    pub style: crate::settings::LoadingStyle,
}

/// App 每帧写入；空快照直接移除临时数据，避免残留旧进度。
///
/// 用 `Arc` 存：同一帧里每条视频消息都要读一次，不能按消息数克隆整张表（H11）。
pub fn install_download_state(ctx: &egui::Context, state: DownloadUiState) {
    let id = egui::Id::unique(DOWNLOAD_STATE_KEY);
    if state.progress.is_empty() {
        ctx.data_mut(|data| data.remove_temp::<std::sync::Arc<DownloadUiState>>(id));
    } else {
        ctx.data_mut(|data| data.insert_temp(id, std::sync::Arc::new(state)));
    }
}

fn download_ui_state(ctx: &egui::Context) -> Option<std::sync::Arc<DownloadUiState>> {
    ctx.data(|data| {
        data.get_temp::<std::sync::Arc<DownloadUiState>>(egui::Id::unique(DOWNLOAD_STATE_KEY))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaUiEvent {
    Open {
        message_id: u64,
    },
    /// 富文本块里的图片：`message_id` 定位消息，`file_id` 定位是哪一张
    /// （图片查看器的播放列表由 App 从该消息的富文本块里现场收集）。
    OpenRichPhoto {
        message_id: u64,
        file_id: i32,
    },
}

/// Additional media actions exposed to App without changing the existing
/// exhaustive MediaUiEvent match used by the current GStreamer controller.
// 圆视频拖动跳转带 f32 比例，所以只能 PartialEq（Eq 要求全字段 Eq）。
#[derive(Debug, Clone, PartialEq)]
pub enum MediaActionEvent {
    OpenFile {
        message_id: u64,
        file_id: i32,
    },
    Download {
        message_id: u64,
        file_id: i32,
    },
    /// 视频下载卡片上的「再点一次暂停」：App 取消这次 downloadFile。
    PauseDownload {
        message_id: u64,
        file_id: i32,
    },
    Retry {
        message_id: u64,
        file_id: i32,
    },
    OpenSticker {
        message_id: u64,
        set_id: i64,
    },
    /// 圆视频：在消息里就地播放 / 暂停（不是打开查看器）。
    ///
    /// App 收到后按 `message_id` 建 / 切一条循环的 GStreamer 会话，画面由
    /// `voice::video_note` 从 `media::video_note::Link` 快照里取。
    /// `muted` 跟随圆盘是否放大。
    PlayNote {
        message_id: u64,
        file_id: i32,
        muted: bool,
    },
    /// 圆视频静音开关（展开 / 收起圆盘时发；只改当前圆视频会话的音量）。
    NoteMuted {
        message_id: u64,
        muted: bool,
    },
    /// 圆视频环形拖动跳转：`ratio` 是 0..=1 的播放位置。
    NoteSeek {
        message_id: u64,
        ratio: f32,
    },
}

pub fn take_events(ctx: &egui::Context) -> Vec<MediaUiEvent> {
    ctx.data_mut(|data| {
        data.remove_temp::<Vec<MediaUiEvent>>(egui::Id::unique("tdeeeg-media-events"))
            .unwrap_or_default()
    })
}

pub fn take_action_events(ctx: &egui::Context) -> Vec<MediaActionEvent> {
    ctx.data_mut(|data| {
        data.remove_temp::<Vec<MediaActionEvent>>(egui::Id::unique("tdeeeg-media-action-events"))
            .unwrap_or_default()
    })
}

pub(crate) fn emit_open(ctx: &egui::Context, message_id: u64) {
    ctx.data_mut(|data| {
        let mut events = data
            .get_temp::<Vec<MediaUiEvent>>(egui::Id::unique("tdeeeg-media-events"))
            .unwrap_or_default();
        events.push(MediaUiEvent::Open { message_id });
        data.insert_temp(egui::Id::unique("tdeeeg-media-events"), events);
    });
}

/// 富文本图片块点击：让 App 按 `message_id` 现场收集该消息里的全部图片做播放列表。
pub(crate) fn emit_open_rich_photo(ctx: &egui::Context, message_id: u64, file_id: i32) {
    ctx.data_mut(|data| {
        let mut events = data
            .get_temp::<Vec<MediaUiEvent>>(egui::Id::unique("tdeeeg-media-events"))
            .unwrap_or_default();
        events.push(MediaUiEvent::OpenRichPhoto {
            message_id,
            file_id,
        });
        data.insert_temp(egui::Id::unique("tdeeeg-media-events"), events);
    });
}

pub(crate) fn emit_action(ctx: &egui::Context, event: MediaActionEvent) {
    ctx.data_mut(|data| {
        let mut events = data
            .get_temp::<Vec<MediaActionEvent>>(egui::Id::unique("tdeeeg-media-action-events"))
            .unwrap_or_default();
        events.push(event);
        data.insert_temp(egui::Id::unique("tdeeeg-media-action-events"), events);
    });
}

/// 单条媒体的显示宽度上限（媒体随气泡上限 460 铺开，任务约定 460 以内）。
const MEDIA_MAX_W: f32 = BUBBLE_MAX;
/// 单条媒体的显示高度上限（historyPhotoBubbleMaxHeight 约 340）。
const MEDIA_MAX_H: f32 = 340.0;
/// 长截图预览框宽度 / 高度上限。
///
/// 长截图（宽高比 < [`LONG_IMAGE_RATIO`] 的竖长图，例如整页聊天记录长图）按原比例
/// 缩到气泡里会只剩一条 46pt 宽的细缝，气泡却被拉到 [`MEDIA_MAX_H`] 高——消息本身
/// 被拉长，画面反而看不清。这种图不再按原比例排：预览框取竖卡片 240×320，贴顶裁切
/// 露出截图抬头（[`Fit::CoverTop`]），点开仍是完整长图。
const LONG_IMAGE_W: f32 = 240.0;
const LONG_IMAGE_H: f32 = 320.0;
/// 判定长截图的宽高比下限（宽 / 高）：比 1:2 更细的竖图才走裁切预览。
/// 26 这种长图，所以单独判。
const LONG_IMAGE_RATIO: f32 = 0.5;
/// 动图单独的上限 320。
const GIF_MAX_W: f32 = 320.0;
/// 相册宫格宽度上限（ALBUM_MAX_WIDTH = MEDIA_MAX = 430）。
const ALBUM_MAX_W: f32 = 430.0;
/// 相册宫格最小宽度（ALBUM_MIN_WIDTH = MEDIA_MIN = 90）。
const ALBUM_MIN_W: f32 = 90.0;
/// 宫格缝隙 2。
const ALBUM_GAP: f32 = 2.0;
/// 单条媒体圆角 12（任务约定 10~12）。
const SINGLE_RADIUS: u8 = 12;
/// 相册外缘圆角 8，圆角只落在整组外侧四角。
const ALBUM_RADIUS: u8 = 8;
/// 没有宽高时的兜底比例 4:3。
const FALLBACK_RATIO: f32 = 4.0 / 3.0;
/// 剧透点击后短暂揭开的时间（秒）。
/// 点击闪光时长（秒）。
const FLASH_SECS: f64 = 0.25;

/// 单条媒体：按 width/height 等比算出显示尺寸，画真实预览 / 占位 + 角标 + 剧透层 + caption。
pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    let MessageContent::Media(media) = &msg.content else {
        return false;
    };
    // 气泡上限与当前可用宽度取小，窄窗口下不横向溢出；小图不放大（fit_size 里 min 1.0）。
    let max_w = ui
        .available_width()
        .min(MEDIA_MAX_W * super::media_factor(ui))
        .max(48.0);
    let max_w = if media.media == MediaType::Animation {
        max_w.min(GIF_MAX_W)
    } else {
        max_w
    };
    let tile = media_box(media, max_w, MEDIA_MAX_H * super::media_factor(ui));
    let size = tile.size;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    // 记录本帧媒体矩形：无说明文字的媒体要把状态行（时间 / 观看 / 署名）压在图上，
    // 由外壳在同一帧读这块矩形来定位。
    ui.ctx().data_mut(|data| {
        data.insert_temp(super::media_rect_id(msg.id), rect);
    });
    let now = ui.input(|i| i.time);
    let revealed = spoiler_revealed(ui, msg, media, now);
    let hovered = response.hovered();
    let radii = single_media_radii(msg);
    let bubble_mask = matches!(msg.shape(), MessageShape::Bubble | MessageShape::Media)
        .then(|| super::bubble_fill(msg));
    let preview = paint_tile(
        ui,
        Tile {
            msg,
            media,
            rect,
            radii,
            bubble_mask,
            variant: 0,
            compact: false,
            hovered,
            now,
            revealed,
            fit: tile.fit,
        },
    );
    handle_click(
        ui,
        msg,
        media,
        &response,
        now,
        revealed,
        preview.state == LoadState::Failed,
    );
    // 非空 caption 时 msg.shape() 是 Bubble，外壳已经套了气泡，这里只补正文。
    let caption = caption_text(&media.caption, &media.caption_entities);
    draw_caption(ui, msg, &caption, size.x, caption_inset(msg));
    true
}

/// 相册宫格：1 张按单条 / 2 张左右并排 / 3 张左一通高右两叠 / 4 张 2x2 / 5~6 张按
/// 行数组合排布；多出来的媒体用 +N 盖在最后一格。
pub fn draw_album(ui: &mut Ui, album: &[&MessageView]) -> bool {
    let file_pad = super::file::album_pad(ui);
    draw_album_impl(ui, album, 0.0, ALBUM_RADIUS, false, file_pad)
}

/// 气泡内相册：照片宫格仍贴气泡内缘（外框 2pt），caption / 状态行由调用方按
/// 8pt 文本内缩排；相格外缘用 10pt 与气泡 12pt 圆角同心。
/// 文件 / 音频相册的外框已经按 8pt 留白，竖排卡片不再二次内缩。
pub fn draw_album_in_bubble(ui: &mut Ui, album: &[&MessageView]) -> bool {
    let stacked = album_is_stacked(album);
    draw_album_impl(
        ui,
        album,
        if stacked {
            0.0
        } else {
            (BUBBLE_TEXT_PAD_X - BUBBLE_MEDIA_INSET_X).max(0.0)
        },
        BUBBLE_RADIUS.saturating_sub(BUBBLE_MEDIA_INSET_X as u8),
        true,
        0.0,
    )
}

fn draw_album_impl(
    ui: &mut Ui,
    album: &[&MessageView],
    caption_inset: f32,
    outer_radius: u8,
    bubble: bool,
    file_pad: f32,
) -> bool {
    let has_media = album
        .iter()
        .any(|msg| matches!(msg.content, MessageContent::Media(_)));
    let has_file = album_is_stacked(album);
    if !has_media && !has_file {
        return false;
    }
    if has_media && !has_file {
        return draw_media_album(ui, album, caption_inset, outer_radius, bubble);
    }
    // 多文件相册的跳转 / 状态行挂在第一条消息上；内容里每条仍各自带 caption。
    super::clear_last_line(ui.ctx(), album[0].id);
    draw_stacked_album(ui, album, caption_inset, outer_radius, file_pad)
}

/// 相册成员是否应进入竖排布局（文件 / 音频，或与媒体混合）。
pub(super) fn album_is_stacked(album: &[&MessageView]) -> bool {
    album
        .iter()
        .any(|msg| matches!(msg.content, MessageContent::File(_)))
}

fn draw_media_album(
    ui: &mut Ui,
    album: &[&MessageView],
    caption_inset: f32,
    outer_radius: u8,
    bubble: bool,
) -> bool {
    let medias: Vec<(&MessageView, &MediaContent)> = album
        .iter()
        .filter_map(|msg| match &msg.content {
            MessageContent::Media(media) => Some((*msg, media)),
            _ => None,
        })
        .collect();
    if medias.is_empty() {
        return false;
    }

    let width = ui.available_width().min(ALBUM_MAX_W).max(ALBUM_MIN_W);

    // 1 张：按单条媒体渲染（任务约定：1 张按单条）。
    if medias.len() == 1 {
        let (msg, media) = medias[0];
        let tile = media_box(media, width, MEDIA_MAX_H * super::media_factor(ui));
        let size = tile.size;
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        ui.ctx().data_mut(|data| {
            data.insert_temp(super::album_rect_id(msg.id), rect);
        });
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        let now = ui.input(|i| i.time);
        let revealed = spoiler_revealed(ui, msg, media, now);
        let hovered = response.hovered();
        // 单张相册按单条媒体排：气泡里圆角同样只落在顶部，无说明文字时四角同心。
        let radii = if bubble {
            single_media_radii(msg)
        } else {
            CornerRadius::same(SINGLE_RADIUS)
        };
        let preview = paint_tile(
            ui,
            Tile {
                msg,
                media,
                rect,
                radii,
                // 气泡里的相册也补「内圆弧 → 气泡外圆弧」白边，圆角才和单条媒体一致。
                bubble_mask: bubble.then(|| super::bubble_fill(msg)),
                variant: 0,
                compact: false,
                hovered,
                now,
                revealed,
                fit: tile.fit,
            },
        );
        handle_click(
            ui,
            msg,
            media,
            &response,
            now,
            revealed,
            preview.state == LoadState::Failed,
        );
        let caption = caption_text(&media.caption, &media.caption_entities);
        draw_caption(ui, msg, &caption, size.x, caption_inset);
        return true;
    }

    let shown = medias.len();
    let ratios: Vec<f32> = medias[..shown]
        .iter()
        .map(|(_, media)| media_ratio(media))
        .collect();
    let cells = album_grid(&ratios, width);
    let height = cells
        .iter()
        .map(|cell| cell.bottom())
        .fold(1.0_f32, f32::max);

    // 整块一次性占位，格子按绝对坐标画：出站气泡是 right_to_left 父布局，
    // 用绝对矩形排布可以完全绕开继承来的横向布局与 available_width。
    let (block, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    // 相册整块矩形：没有说明文字时状态行要压在这块宫格的右下角。
    ui.ctx().data_mut(|data| {
        data.insert_temp(super::album_rect_id(medias[0].0.id), block);
    });
    let now = ui.input(|i| i.time);
    for (index, (cell, pair)) in cells.iter().zip(medias.iter()).enumerate() {
        let (msg, media) = *pair;
        let rect = Rect::from_min_size(block.min + cell.min.to_vec2(), cell.size());
        let radii = cell_radii(block, rect, outer_radius);
        let response = ui
            .interact(
                rect,
                ui.scope_id().with(("media-album-tile", msg.id)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let revealed = spoiler_revealed(ui, msg, media, now);
        let compact = rect.width().min(rect.height()) < 170.0;
        let preview = paint_tile(
            ui,
            Tile {
                msg,
                media,
                rect,
                radii,
                bubble_mask: bubble.then(|| super::bubble_fill(msg)),
                variant: index as u8,
                compact,
                hovered: response.hovered(),
                now,
                revealed,
                // 宫格里每张图格子尺寸是排布好的，只做居中 cover 裁切。
                fit: Fit::Cover,
            },
        );
        handle_click(
            ui,
            msg,
            media,
            &response,
            now,
            revealed,
            preview.state == LoadState::Failed,
        );
    }

    // 整组只显示一条 caption：组内最后一条非空描述。
    // 状态行按整组第一条消息取，所以最后一行也记在它名下。
    let caption = album_caption(album);
    draw_caption(ui, medias[0].0, &caption, width, caption_inset);
    true
}

/// 文件相册（document / audio）以及混合相册：TDLib 不允许它们进照片宫格，
/// 也按竖排逐条排列。这里不再过滤非 Media 成员，避免整组只剩时间行。
fn draw_stacked_album(
    ui: &mut Ui,
    album: &[&MessageView],
    caption_inset: f32,
    outer_radius: u8,
    file_pad: f32,
) -> bool {
    let Some(first) = album.first().copied() else {
        return false;
    };
    let content_width = (ui.available_width() - file_pad * 2.0).clamp(ALBUM_MIN_W, ALBUM_MAX_W);
    let file_width = super::file::stacked_width(ui).min(content_width);
    for (index, msg) in album.iter().enumerate() {
        if index > 0 {
            ui.add_space(6.0);
        }
        let note_id = if index + 1 == album.len() {
            first.id
        } else {
            msg.id
        };
        match &msg.content {
            MessageContent::File(item) => {
                ui.horizontal(|ui| {
                    // 左右同宽让位：右侧下载按钮不能贴到气泡边（气泡内这层 pad 由外框负责）。
                    // 行内不能再吃 item_spacing，否则右侧会多出 8pt、卡片偏左。
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(file_pad);
                    ui.vertical(|ui| {
                        ui.set_max_width(content_width);
                        let width = super::file::card(ui, msg, item, Some(file_width));
                        let caption = caption_text(&item.caption, &item.caption_entities);
                        draw_caption_for(ui, note_id, &caption, width, 0.0);
                    });
                    ui.add_space(file_pad);
                });
            }
            MessageContent::Media(media) => {
                draw_stacked_media(
                    ui,
                    msg,
                    media,
                    content_width,
                    caption_inset,
                    note_id,
                    outer_radius,
                );
            }
            _ => super::draw_all(ui, msg, super::RowOpts::default()),
        }
    }
    true
}

fn draw_stacked_media(
    ui: &mut Ui,
    msg: &MessageView,
    media: &MediaContent,
    width: f32,
    caption_inset: f32,
    note_id: i64,
    outer_radius: u8,
) {
    let tile = media_box(media, width, MEDIA_MAX_H * super::media_factor(ui));
    let size = tile.size;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let now = ui.input(|i| i.time);
    let revealed = spoiler_revealed(ui, msg, media, now);
    let radii = CornerRadius::same(outer_radius.min(SINGLE_RADIUS));
    let preview = paint_tile(
        ui,
        Tile {
            msg,
            media,
            rect,
            radii,
            bubble_mask: None,
            variant: 0,
            compact: false,
            hovered: response.hovered(),
            now,
            revealed,
            fit: tile.fit,
        },
    );
    handle_click(
        ui,
        msg,
        media,
        &response,
        now,
        revealed,
        preview.state == LoadState::Failed,
    );
    let caption = caption_text(&media.caption, &media.caption_entities);
    draw_caption_for(ui, note_id, &caption, size.x, caption_inset);
}

// ── 单块媒体 ────────────────────────────────────────────────

/// 画一块媒体所需的全部参数。
///
/// 十一个参数分散在调用点上时，`fit` 这种只对长截图生效的开关极易漏传（宫格 /
/// 单条 / 竖排三条路径都要各自决定），收进结构体后调用点显式写字段。
struct Tile<'a> {
    msg: &'a MessageView,
    media: &'a MediaContent,
    rect: Rect,
    radii: CornerRadius,
    bubble_mask: Option<Color32>,
    variant: u8,
    compact: bool,
    hovered: bool,
    now: f64,
    revealed: bool,
    /// 预览贴图在 `rect` 里的填充方式（长截图贴顶裁切，其余居中 cover）。
    fit: Fit,
}

/// 画一块媒体：真实缩略图 / 本地图片预览 + 类型角标 + hover/点击态 + 剧透层。
fn paint_tile(ui: &Ui, tile: Tile<'_>) -> super::media_cache::Preview {
    let Tile {
        msg,
        media,
        rect,
        radii,
        bubble_mask,
        variant,
        compact,
        hovered,
        now,
        revealed,
        fit,
    } = tile;
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return super::media_cache::Preview::none(LoadState::Unavailable);
    }
    let compact = compact || rect.width().min(rect.height()) < 120.0;
    let (top, bottom) = tile_gradient(msg.accent, media, variant);
    // 视频和动图没有真实封面时不铺渐变底：视频此时连播放按钮都还没有可依附的画面，
    // 统一留给下面的闪烁骨架；其它媒体仍保留渐变 + 类型图标的占位。
    let gradient_hidden = matches!(media.media, MediaType::Animation | MediaType::Video);
    if !gradient_hidden {
        paint_gradient_tile(ui, rect, radii, top, bottom);
    }
    let mid = theme::blend(top, bottom, 0.5);
    let glyph = with_alpha(theme::contrast_text(mid), if hovered { 205 } else { 150 });
    let min_side = rect.width().min(rect.height());
    let masked = media.spoiler && !revealed;

    let mime = media.mime_type.to_ascii_lowercase();
    let extension = media
        .file_name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    // 原始文件（原图 / 静态动图）才需要整份下载；视频走流式，不在消息格子里拉全文件。
    let wants_full = match media.media {
        MediaType::Photo => true,
        MediaType::Animation => {
            !mime.starts_with("video/")
                && !matches!(
                    extension.as_str(),
                    "mp4" | "mov" | "mkv" | "webm" | "m4v" | "gif" | "webp"
                )
                && !matches!(mime.as_str(), "image/gif" | "image/webp")
        }
        _ => false,
    };
    // 自动下载开关：关掉（或超出体积上限）时只铺已到手的缩略图，不拉整份原图。
    // 用户点开查看器 / 点「下载」时走的是手动请求，不受这里限制。
    let allow_full = wants_full
        && crate::ui::components::auto_gate::allows(
            ui,
            crate::settings::auto_download::AutoMediaKind::Photo,
            media.file_size,
        );
    // 贴图按当前四角逐角烘焙：任何方角都必须保住像素，否则圆角遮罩之外
    // 会透出占位渐变，看起来像媒体角落缺了一块。
    let preview = super::media_cache::paint_fit(
        ui,
        rect,
        media.file_id,
        media.local_path.as_deref(),
        media.photo.as_ref(),
        radii,
        allow_full,
        crate::tdlib::queue::Priority::High,
        fit,
    );

    if !preview.painted {
        match media.media {
            MediaType::Animation => {
                crate::ui::components::sticker::paint_placeholder(ui, rect, None)
            }
            MediaType::Video => paint_media_skeleton(ui, rect, radii),
            _ => {}
        }
    }

    if hovered && !masked {
        overlay(ui, rect, radii, with_alpha(theme::contrast_text(mid), 16));
    }
    if let Some(alpha) = flash_alpha(ui, msg, now) {
        overlay(
            ui,
            rect,
            radii,
            with_alpha(theme::contrast_text(mid), alpha),
        );
    }

    let progress = video_progress(ui, msg, media, now);
    match media.media {
        MediaType::Photo => {
            if !preview.painted {
                paint_center_icon(ui, rect, Icon::Image, compact, glyph);
            }
        }
        MediaType::Video => {
            // 视频还没下载完成：左上角是「下载按钮 + 时长 + 大小 / 字节进度」卡片；
            // 下载完成后退回时长角标。
            let ready =
                download_state(media.file_id, media.local_path.as_deref()) == LoadState::Ready;
            if media.file_id > 0 && !ready && !masked {
                paint_video_download_chip(ui, msg, media, rect, compact);
            } else if media.duration > 0 && rect.width() >= 56.0 && rect.height() >= 34.0 {
                badge(
                    ui,
                    rect.left_top() + vec2(6.0, 6.0),
                    Align2::LEFT_TOP,
                    &duration_text(media.duration),
                    compact,
                );
            }
            match progress {
                Some(bar) => {
                    paint_progress(ui, rect, &bar);
                    if bar.playing && hovered {
                        paint_pause(ui, rect, compact, hovered);
                    } else {
                        paint_play(ui, rect, compact, hovered);
                    }
                    if rect.width() >= 96.0 {
                        let remaining =
                            (((1.0 - bar.progress) * media.duration as f32).round() as i32).max(0);
                        badge(
                            ui,
                            rect.right_top() + vec2(-6.0, 6.0),
                            Align2::RIGHT_TOP,
                            &format!("-{}", duration_text(remaining)),
                            compact,
                        );
                    }
                }
                None => paint_play(ui, rect, compact, hovered),
            }
            if !compact && min_side >= 92.0 {
                let side = (min_side * 0.10).clamp(12.0, 16.0);
                let icon_rect = Rect::from_center_size(
                    rect.right_bottom() + vec2(-(6.0 + side * 0.5), -(6.0 + side * 0.5)),
                    Vec2::splat(side),
                );
                icons::paint(
                    ui,
                    Icon::Video,
                    icon_rect,
                    with_alpha(theme::contrast_text(mid), 150),
                );
            }
        }
        MediaType::Animation => {
            if preview.painted && rect.width() >= 44.0 && rect.height() >= 28.0 {
                badge(
                    ui,
                    rect.left_top() + vec2(6.0, 6.0),
                    Align2::LEFT_TOP,
                    "GIF",
                    compact,
                );
            }
        }
        MediaType::Story => {
            if rect.width() >= 44.0 && rect.height() >= 28.0 {
                badge(
                    ui,
                    rect.left_top() + vec2(6.0, 6.0),
                    Align2::LEFT_TOP,
                    &crate::i18n::tr("Story", "故事"),
                    compact,
                );
            }
        }
        MediaType::Paid => {
            if rect.width() >= 60.0 && rect.height() >= 28.0 {
                badge(
                    ui,
                    rect.left_top() + vec2(6.0, 6.0),
                    Align2::LEFT_TOP,
                    &crate::i18n::tr("PaidMedia", "付费媒体"),
                    compact,
                );
            }
        }
    }

    if preview.state == LoadState::Failed && media.media != MediaType::Animation {
        paint_preview_error(ui, rect, radii, compact);
    }
    if media.spoiler {
        let phase =
            crate::ui::components::spoiler::reveal_phase(ui.ctx(), spoiler_state_id(msg.id), now);
        match phase {
            crate::ui::components::spoiler::RevealPhase::Hidden => paint_spoiler(
                ui,
                rect,
                radii,
                hovered,
                now,
                media.photo.as_ref(),
                spoiler_state_id(msg.id).value(),
                0.0,
            ),
            crate::ui::components::spoiler::RevealPhase::Revealing(progress) => paint_spoiler(
                ui,
                rect,
                radii,
                false,
                now,
                media.photo.as_ref(),
                spoiler_state_id(msg.id).value(),
                progress,
            ),
            crate::ui::components::spoiler::RevealPhase::Revealed => {}
        }
    }
    if let Some(fill) = bubble_mask {
        paint_bubble_corner_mask(ui, rect, radii, fill);
    }
    preview
}

/// 用气泡底色切掉媒体圆角处的方角（四角按各自半径）。
///
/// 预览纹理、视频帧、骨架可能来自不同管线，不能保证都吃同一套圆角；这一层
/// 直接按气泡外缘的 2pt 内缩 + 内半径（10pt）裁出圆弧，保证对角处白边厚度
/// 与顶部 / 左右一致。
///
/// 只补「内圆弧 → 气泡外圆弧」这一圈环形区域。媒体矩形是方角，它的角点比气泡
/// 外圆角还多出 2pt（对角线方向 2.8pt），按整个角方格填白会让白边在圆角外侧
/// `bubble_top_mask_stays_inside_outer_corner`）。
///
/// 四角都补：底部两角在「媒体下缘就是气泡下缘」（无说明文字）时同样是圆角，
/// 否则方角会盖住气泡下缘的圆弧。
fn paint_bubble_corner_mask(ui: &Ui, rect: Rect, radii: CornerRadius, fill: Color32) {
    use std::f32::consts::{PI, TAU};
    let painter = ui.painter().with_clip_rect(rect);
    let inset = radii;
    // (圆心 x, 圆心 y, 半径, 起始角, 结束角)
    let corners = [
        (
            rect.left() + inset.nw as f32,
            rect.top() + inset.nw as f32,
            inset.nw as f32,
            PI,
            1.5 * PI,
        ),
        (
            rect.right() - inset.ne as f32,
            rect.top() + inset.ne as f32,
            inset.ne as f32,
            1.5 * PI,
            TAU,
        ),
        (
            rect.left() + inset.sw as f32,
            rect.bottom() - inset.sw as f32,
            inset.sw as f32,
            0.5 * PI,
            PI,
        ),
        (
            rect.right() - inset.se as f32,
            rect.bottom() - inset.se as f32,
            inset.se as f32,
            0.0,
            0.5 * PI,
        ),
    ];
    for (cx, cy, radius, from, to) in corners {
        if radius <= 0.0 {
            continue;
        }
        paint_corner_mask(&painter, pos2(cx, cy), radius, from, to, fill);
    }
}

/// 画一圈「媒体圆角外侧 → 气泡圆角外侧」的环形遮罩。
///
/// 内外圆角**同心**：媒体相对气泡四周各内缩 [`BUBBLE_MEDIA_INSET_X`]，外圆角半径
/// 就是 `radius + inset`（气泡 12 = 媒体 10 + 2）。不能从角点向内侧圆弧画三角扇——
/// 媒体的方角点在气泡圆角**外面**（对角线方向多出 `2 × (√2 - 1) ≈ 2.8pt`），整块
/// 角方格填白会在圆角外侧支出一小截，看上去像卡片顶部多了一个直角尖。
///
/// 环带宽度恒为 `inset`，所以圆角处的白边和顶部 / 左右直边一样厚。内缘不再额外
/// 描弧：描边会往两侧各摊 0.5pt，圆角处反而比直边厚一圈。
fn paint_corner_mask(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    from: f32,
    to: f32,
    fill: Color32,
) {
    // 外缘 = 气泡外圆角，内缘 = 媒体自身圆角：两者同心，白边厚度处处等于
    // [`BUBBLE_MEDIA_INSET_X`]（2pt），和顶部 / 左右直边一致。内缘往里多留 1pt 会
    // 让对角线方向的白边变成 3pt——正是本函数要避免的「圆角处白边更厚」。
    let inner = radius;
    let outer = radius + BUBBLE_MEDIA_INSET_X;
    if outer - inner <= 0.01 {
        return;
    }
    // 8 段：半径 10～12pt 的圆弧上弦高误差 < 0.1pt，同时顶点数（18）与
    // `video_without_preview_skips_gradient_tile` 里「小 Mesh ≠ 渐变底」的判定一致。
    const SEGMENTS: usize = 8;
    let mut mesh = Mesh::default();
    for step in 0..=SEGMENTS {
        let angle = from + (to - from) * step as f32 / SEGMENTS as f32;
        let dir = vec2(angle.cos(), angle.sin());
        mesh.colored_vertex(center + dir * inner, fill);
        mesh.colored_vertex(center + dir * outer, fill);
    }
    for step in 0..SEGMENTS as u32 {
        let base = step * 2;
        mesh.add_triangle(base, base + 1, base + 3);
        mesh.add_triangle(base, base + 3, base + 2);
    }
    painter.add(Shape::mesh(mesh));
}

/// 解码 / 本地路径失败：保留媒体底，压一层可读的错误提示；点击整格走重试。
fn paint_preview_error(ui: &Ui, rect: Rect, radii: CornerRadius, compact: bool) {
    overlay(ui, rect, radii, scrim(150));
    let side = if compact { 14.0 } else { 18.0 };
    let icon = Rect::from_center_size(rect.center() - vec2(0.0, 7.0), Vec2::splat(side));
    icons::paint(ui, Icon::AlertTriangle, icon, scrim_text());
    if rect.width() >= 72.0 && rect.height() >= 44.0 {
        ui.painter().text(
            rect.center() + vec2(0.0, 10.0),
            Align2::CENTER_CENTER,
            crate::i18n::tr("Retry", "重试"),
            FontId::proportional(11.0),
            scrim_text(),
        );
    }
}

/// 视频封面还没有真实像素时的全矩形闪烁骨架（圆角与媒体格一致）。
///
/// 骨架节奏与 `sticker::paint_placeholder` 保持一致；不能复用它的等边方形，
/// 否则 16:9 视频会只亮中间一块。
fn paint_media_skeleton(ui: &Ui, rect: Rect, radii: CornerRadius) {
    if !ui.is_rect_visible(rect) || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let phase = ui.input(|input| input.time) as f32 * std::f32::consts::TAU / 1.4;
    let tint = theme::text_faint().gamma_multiply(0.18 + 0.14 * (0.5 + 0.5 * phase.sin()));
    ui.painter().rect_filled(rect, radii, tint);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(40));
}

/// 缩略图柔和渐变的两个端色：借用主题头像色板（按 msg.accent 取）+ card_bg 混合。
///
/// 媒体缩略图属于「内容本身的颜色」：这里只借主题色板的色相，深浅交给 card_bg 过渡，
/// 所以浅色（奶白 → 粉彩）和深色（墨色 → 低饱和深色）主题下都协调、不发灰。
fn tile_gradient(accent: u8, media: &MediaContent, variant: u8) -> (Color32, Color32) {
    let (top, bottom) = theme::avatar_gradient(accent as usize + variant as usize);
    let (light, dark) = match media.media {
        MediaType::Video => (0.72, 0.52),
        MediaType::Animation => (0.66, 0.56),
        _ => (0.56, 0.62),
    };
    let tint = if theme::is_dark() { dark } else { light };
    let bg = theme::card_bg();
    (
        theme::blend(bg, top, tint),
        theme::blend(bg, bottom, (tint * 0.95).min(1.0)),
    )
}

/// 用三角形扇画一块「圆角矩形内的对角渐变」：中心点 + 圆角矩形周边顶点，逐顶点取色。
/// 线性渐变在三角形内是精确插值，所以用很少的顶点也能得到无带状过渡的柔和底；
/// egui 没有「圆角裁剪」，用几何顶点而不是贴图/裁切，圆角抗锯齿交给 epaint。
fn paint_gradient_tile(ui: &Ui, rect: Rect, radii: CornerRadius, top: Color32, bottom: Color32) {
    let sample = |p: Pos2| {
        let fx = ((p.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
        let fy = ((p.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
        // 左上 → 右下，纵向权重略大：接近真实缩略图的柔和光感。
        theme::blend(top, bottom, fx * 0.38 + fy * 0.62)
    };
    let perimeter = rounded_image::rounded_perimeter(rect, radii);
    if perimeter.len() < 3 {
        ui.painter().rect_filled(rect, radii, sample(rect.center()));
        return;
    }
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), sample(rect.center()));
    for point in &perimeter {
        mesh.colored_vertex(*point, sample(*point));
    }
    let n = perimeter.len() as u32;
    for i in 1..n {
        mesh.add_triangle(0, i, i + 1);
    }
    mesh.add_triangle(0, n, 1);
    ui.painter().add(Shape::mesh(mesh));
}

/// 中央低对比类型图标（Photo / Animation）。
fn paint_center_icon(ui: &Ui, rect: Rect, icon: Icon, compact: bool, color: Color32) {
    let min_side = rect.width().min(rect.height());
    // 极端长宽比（全景 / 长截图）下格子会非常窄，图标不画，避免溢出到格子外。
    if min_side < 22.0 {
        return;
    }
    let scale = if compact { 0.26 } else { 0.20 };
    let side = (min_side * scale).clamp(14.0, 42.0);
    if side < 10.0 {
        return;
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(side)),
        color,
    );
}

/// 角标底色：压在媒体上的固定黑罩（黑 60%），与明暗主题无关；
/// 这是「媒体覆盖层」不是主题色，理由同 ui/message/mod.rs::placeholder_box 里的 tag_bg。
fn scrim(alpha: u8) -> Color32 {
    Color32::from_black_alpha(alpha)
}

/// 黑罩上的文字 / 图形色（白）。
fn scrim_text() -> Color32 {
    theme::contrast_text(scrim(160))
}

/// 小角标（时长 / GIF / 故事 / 付费媒体）：黑底白字、10pt、圆角 4。
/// 未下载视频左上角的卡片文案：(时长, 大小 / 字节进度)。
///
/// - 未开始下载：第一行时长、第二行总大小；
/// - 下载中：第二行换成「已下载/总量」（0 KB/242.4 MB），时长保持在第一行。
fn video_download_lines(
    duration: i32,
    total: i64,
    progress: Option<(i64, i64)>,
) -> (Option<String>, Option<String>) {
    let top = (duration > 0).then(|| duration_text(duration));
    let bottom = match progress {
        Some((downloaded, known_total)) => {
            let total = if known_total > 0 { known_total } else { total };
            if total <= 0 {
                None
            } else {
                let left = if downloaded <= 0 {
                    "0 KB".to_string()
                } else {
                    file_size_text(downloaded)
                };
                Some(format!("{}/{}", left, file_size_text(total)))
            }
        }
        None => (total > 0).then(|| file_size_text(total)),
    };
    (top, bottom)
}

/// 视频消息未下载时的左上角卡片：通用下载指示器 + 时长 + 大小或字节进度。
///
/// 点击卡片按当前状态发对应动作：未开始 → Download（App 侧 request_download）；
/// 下载中 → PauseDownload（App 侧 cancelDownloadFile，卡片回到下载图标）。
/// 同时把 msg-media-click 的当帧护栏写掉，外层「点开查看器」不会再抢这一下。
fn paint_video_download_chip(
    ui: &Ui,
    msg: &MessageView,
    media: &MediaContent,
    rect: Rect,
    compact: bool,
) {
    let state = download_ui_state(ui.ctx());
    let progress = state
        .as_ref()
        .and_then(|state| state.progress.get(&media.file_id).copied());
    let style = state.as_ref().map(|state| state.style).unwrap_or_default();
    let click = chip_click_action(progress.is_some());
    let (top_line, bottom_line) = video_download_lines(media.duration, media.file_size, progress);
    if top_line.is_none() && bottom_line.is_none() {
        return;
    }
    // 左上角卡片贴着视频角：内边距 / 图文间距 / 图标都收紧，避免比时长角标大一圈。
    let pad = 4.0;
    let icon_side = if compact { 14.0 } else { 16.0 };
    let gap = 4.0;
    let top_font = FontId::proportional(if compact { 10.5 } else { 12.0 });
    let bottom_font = FontId::proportional(if compact { 9.5 } else { 10.5 });
    let top_galley =
        top_line.map(|line| ui.painter().layout_no_wrap(line, top_font, Color32::WHITE));
    let bottom_galley = bottom_line.map(|line| {
        ui.painter()
            .layout_no_wrap(line, bottom_font, Color32::from_white_alpha(185))
    });
    let text_w = top_galley
        .iter()
        .chain(bottom_galley.iter())
        .map(|galley| galley.size().x)
        .fold(0.0_f32, f32::max);
    let mut text_h = 0.0;
    if let Some(galley) = top_galley.as_ref() {
        text_h += galley.size().y;
    }
    if let Some(galley) = bottom_galley.as_ref() {
        text_h += galley.size().y;
    }
    let panel_h = (text_h.max(icon_side) + pad * 2.0).max(24.0);
    let panel_w = pad * 2.0 + icon_side + gap + text_w;
    // 太窄 / 太矮的格子不画卡片：会盖掉大半画面（相册小格）。
    if panel_w > rect.width() - 12.0 || panel_h > rect.height() - 12.0 {
        return;
    }
    let panel = Rect::from_min_size(rect.left_top() + vec2(6.0, 6.0), vec2(panel_w, panel_h));
    let response = ui
        .interact(
            panel,
            egui::Id::unique(("video-download-chip", msg.id, media.file_id)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = response.hovered();
    ui.painter().rect_filled(
        panel,
        CornerRadius::same(8),
        Color32::from_black_alpha(if hovered { 180 } else { 150 }),
    );
    let icon_rect = Rect::from_center_size(
        pos2(panel.left() + pad + icon_side * 0.5, panel.center().y),
        Vec2::splat(icon_side),
    );
    match click {
        ChipClick::Download => {
            icons::paint(ui, Icon::Download, icon_rect.shrink(2.0), Color32::WHITE)
        }
        ChipClick::Pause => {
            let total = progress
                .map(|(_, known_total)| {
                    if known_total > 0 {
                        known_total
                    } else {
                        media.file_size
                    }
                })
                .unwrap_or(media.file_size);
            // 0 < 进度 < 1 才画确定性进度，否则不定态。
            let ratio = progress.and_then(|(downloaded, _)| {
                let total = total.max(1);
                let value = (downloaded.max(0) as f32 / total as f32).clamp(0.0, 1.0);
                (downloaded > 0 && value < 1.0).then_some(value)
            });
            // 通用加载指示器（设置 → 外观 → 加载指示器），不再手画圆弧；
            // 暂停后这里直接回到下载图标，不再画暂停 / 继续图标。
            crate::ui::components::loaders::paint(
                ui,
                crate::ui::components::loaders::from_loading_style(style),
                icon_rect,
                Color32::WHITE,
                icon_side,
                ratio,
            );
        }
    }
    let text_left = icon_rect.right() + gap;
    let mut y = panel.center().y - text_h * 0.5;
    if let Some(galley) = top_galley {
        let height = galley.size().y;
        ui.painter()
            .galley(pos2(text_left, y), galley, Color32::WHITE);
        y += height;
    }
    if let Some(galley) = bottom_galley {
        ui.painter()
            .galley(pos2(text_left, y), galley, Color32::from_white_alpha(185));
    }
    if response.clicked() {
        // 外层「点媒体打开查看器」的护栏：同一帧同一消息只认一次点击。
        let frame = ui.ctx().cumulative_frame_nr();
        ui.ctx().data_mut(|data| {
            data.insert_temp(egui::Id::unique(("msg-media-click", msg.id)), frame);
        });
        let message_id = msg.id.max(0) as u64;
        let file_id = media.file_id;
        let event = match click {
            ChipClick::Download => MediaActionEvent::Download {
                message_id,
                file_id,
            },
            ChipClick::Pause => MediaActionEvent::PauseDownload {
                message_id,
                file_id,
            },
        };
        emit_action(ui.ctx(), event);
        ui.ctx().request_repaint();
    }
    if progress.is_some() {
        // 下载中：进度靠 updateFile 推动，这里也保持低频重绘，环形进度不会僵住。
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }
}

/// 卡片点击语义：未开始 → 下载；下载中 → 暂停（取消本次 downloadFile，
/// 再次点击从断点续传）。
///
/// 不用 TDLib 的 toggleDownloadIsPaused：那只对「下载列表」里的文件有效，
/// 消息卡片走的是 downloadFile，调用会得到错误回复且下载继续。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChipClick {
    Download,
    Pause,
}

fn chip_click_action(downloading: bool) -> ChipClick {
    if downloading {
        ChipClick::Pause
    } else {
        ChipClick::Download
    }
}

fn badge(ui: &Ui, anchor: Pos2, align: Align2, text: &str, compact: bool) -> Rect {
    let color = scrim_text();
    let size = if compact { 9.0 } else { 10.0 };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    let pad = if compact {
        vec2(4.0, 1.0)
    } else {
        vec2(6.0, 2.0)
    };
    let rect = align.anchor_size(anchor, galley.size() + pad * 2.0);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(4), scrim(160));
    ui.painter().galley(rect.min + pad, galley, color);
    rect
}

/// 视频播放钮：半透明黑圆 + 实心白三角。
fn paint_play(ui: &Ui, rect: Rect, compact: bool, hovered: bool) {
    if rect.width().min(rect.height()) < 28.0 {
        return;
    }
    let radius = play_radius(rect, compact);
    // 这里 hover 加深黑罩。
    let alpha = if hovered { 178 } else { 128 };
    ui.painter()
        .circle_filled(rect.center(), radius, scrim(alpha));
    let s = radius * 0.52;
    let center = rect.center() + vec2(radius * 0.06, 0.0);
    ui.painter().add(Shape::convex_polygon(
        vec![
            center + vec2(-s * 0.62, -s),
            center + vec2(-s * 0.62, s),
            center + vec2(s, 0.0),
        ],
        scrim_text(),
        Stroke::NONE,
    ));
}

/// 视频暂停钮（播放中悬停显示）。
fn paint_pause(ui: &Ui, rect: Rect, compact: bool, hovered: bool) {
    if rect.width().min(rect.height()) < 28.0 {
        return;
    }
    let radius = play_radius(rect, compact);
    let alpha = if hovered { 178 } else { 128 };
    ui.painter()
        .circle_filled(rect.center(), radius, scrim(alpha));
    let bar_w = (radius * 0.14).max(1.5);
    let bar_h = radius * 0.52;
    for dx in [-radius * 0.22, radius * 0.22] {
        let bar = Rect::from_center_size(rect.center() + vec2(dx, 0.0), vec2(bar_w, bar_h * 2.0));
        ui.painter()
            .rect_filled(bar, CornerRadius::same(1), scrim_text());
    }
}

/// 播放圆钮半径：相册小格 32px、单条大格随短边放大。
fn play_radius(rect: Rect, compact: bool) -> f32 {
    let min_side = rect.width().min(rect.height());
    if compact {
        (min_side * 0.16).clamp(10.0, 16.0)
    } else {
        (min_side * 0.11).clamp(15.0, 24.0)
    }
}

/// 视频内联进度条：播放进度 + 已缓冲区间。
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct VideoBar {
    pub playing: bool,
    /// 已播放比例 0..1。
    pub progress: f32,
    /// 已缓冲区间（0..1）：只对「还在流式下载」的视频有意义。
    pub buffered: Vec<(f32, f32)>,
}

/// 视频内联进度：底部 2px 细条。
///
/// 只画真实存在的区间：已缓冲字节区间（白 30%）+ 已播放部分（白）。
/// 用户看到的就是「一条覆盖整段视频宽度的白色进度条」（像整片下载），而不是
/// 「已缓冲区间」。没有已缓冲区间（本地整段可用）就什么都不画。
fn paint_progress(ui: &Ui, rect: Rect, bar: &VideoBar) {
    let inset = (rect.width() * 0.03).clamp(6.0, 12.0);
    let track = Rect::from_min_max(
        pos2(rect.left() + inset, rect.bottom() - 3.0),
        pos2(rect.right() - inset, rect.bottom() - 1.0),
    );
    if track.width() <= 0.0 {
        return;
    }
    let painter = ui.painter();
    // 进度条压在媒体上，用固定白色半透明（白 30% + 白进度）
    // 属于「媒体覆盖层」内容色、不随主题色走，理由同 scrim。
    let played = bar.progress.clamp(0.0, 1.0);
    for (start, end) in &bar.buffered {
        // 已播放部分由下面的白色进度覆盖，这里只补它右侧的缓冲段。
        let start = start.clamp(0.0, 1.0).max(played);
        let end = end.clamp(0.0, 1.0);
        if end <= start {
            continue;
        }
        painter.rect_filled(
            Rect::from_min_max(
                pos2(track.left() + track.width() * start, track.top()),
                pos2(track.left() + track.width() * end, track.bottom()),
            ),
            CornerRadius::same(1),
            Color32::from_white_alpha(64),
        );
    }
    if played > 0.0 {
        painter.rect_filled(
            Rect::from_min_max(
                track.min,
                pos2(track.left() + track.width() * played, track.bottom()),
            ),
            CornerRadius::same(1),
            Color32::from_white_alpha(230),
        );
    }
}

/// 剧透遮罩：统一走 `components::spoiler`（模糊缩略图 + 0x54 黑底 + 粒子）。
/// 点击后从中央向外扩散揭开，本次对话会话内保持（状态由 `spoiler_revealed` 读写）。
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

/// 相册超过上限时，在最后一格压暗并标 +N。
/// 半透明纯色覆盖层（hover / 点击闪光）：圆角与格子一致。
fn overlay(ui: &Ui, rect: Rect, radii: CornerRadius, color: Color32) {
    if color.a() == 0 {
        return;
    }
    ui.painter().rect_filled(rect, radii, color);
}

// ── 交互（纯视觉状态，不播放、不联网、不跑线程）────────────────

/// 点击：剧透先揭开；预览失败时重试；其余向 App 发出打开事件。
fn handle_click(
    ui: &Ui,
    msg: &MessageView,
    media: &MediaContent,
    response: &egui::Response,
    now: f64,
    revealed: bool,
    preview_failed: bool,
) {
    if !response.clicked() {
        return;
    }
    let frame = ui.ctx().cumulative_frame_nr();
    let guard = egui::Id::unique(("msg-media-click", msg.id));
    if ui.ctx().data(|data| data.get_temp::<u64>(guard)) == Some(frame) {
        return;
    }
    ui.ctx().data_mut(|data| data.insert_temp(guard, frame));
    if std::env::var_os("TD_TRACE").is_some() {
        eprintln!(
            "[media-click] id={} media={:?} failed={} revealed={}",
            msg.id, media.media, preview_failed, revealed
        );
    }

    if media.spoiler && !revealed {
        crate::ui::components::spoiler::reveal(ui.ctx(), spoiler_state_id(msg.id), now);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
        return;
    }

    if preview_failed {
        let file_id = media
            .photo
            .as_ref()
            .map(|photo| photo.file_id)
            .filter(|id| *id > 0)
            .unwrap_or(media.file_id);
        if file_id > 0 {
            super::media_cache::request(
                ui,
                response.rect,
                file_id,
                crate::tdlib::queue::Priority::High,
            );
        } else {
            super::media_cache::invalidate(0, media.local_path.as_deref());
        }
        emit_action(
            ui.ctx(),
            MediaActionEvent::Retry {
                message_id: msg.id.max(0) as u64,
                file_id,
            },
        );
        ui.ctx().request_repaint();
        return;
    }

    ui.ctx()
        .data_mut(|data| data.insert_temp(egui::Id::unique(("msg-media-flash", msg.id)), now));
    emit_open(ui.ctx(), msg.id.max(0) as u64);
    ui.ctx().request_repaint();
}

/// 视频播放进度：只读 App/GStreamer 快照 + TDLib 已下载区间。
///
/// 没有播放快照、也没有任何已缓冲区间时返回 None（不画进度条）。
fn video_progress(ui: &Ui, msg: &MessageView, media: &MediaContent, _now: f64) -> Option<VideoBar> {
    if media.media != MediaType::Video {
        return None;
    }
    let state =
        super::playback::get(ui.ctx()).filter(|state| state.message_id == msg.id.max(0) as u64);
    let playing = state.is_some_and(|state| state.playing);
    let progress = state.map(|state| state.ratio()).unwrap_or(0.0);
    if playing {
        ui.ctx().request_repaint();
    }
    let buffered = video_buffered_ranges(media);
    if !playing && progress <= 0.0 && buffered.is_empty() {
        return None;
    }
    Some(VideoBar {
        playing,
        progress,
        buffered,
    })
}

/// 流式视频的已缓冲区间（0..1，按文件字节折算）。
///
/// 整段已经下载好（消息带本地路径或 store::media_files 登记了路径）时不返回区间：
/// 那时整宽都可读，画出来就是覆盖整段视频的白条，看起来像「整片下载」——
/// 正是用户报告的假进度条。只有还在流式下载的视频才按真实已下载字节区间画。
fn video_buffered_ranges(media: &MediaContent) -> Vec<(f32, f32)> {
    if media.file_id <= 0 || media.file_size <= 0 {
        return Vec::new();
    }
    if media
        .local_path
        .as_deref()
        .is_some_and(|path| path.is_file())
        || crate::store::media_files::get(media.file_id).is_some_and(|path| path.is_file())
    {
        return Vec::new();
    }
    let total = media.file_size as f64;
    crate::tdlib::file_stream::shared()
        .buffered_ranges(media.file_id)
        .into_iter()
        .filter_map(|(start, end)| {
            let begin = (start as f64 / total).clamp(0.0, 1.0) as f32;
            let end = (end as f64 / total).clamp(0.0, 1.0) as f32;
            (end > begin).then_some((begin, end))
        })
        .collect()
}

/// 剧透是否已完全揭示（动画结束后才为 true；期间点击不会误打开查看器）。
fn spoiler_revealed(ui: &Ui, msg: &MessageView, media: &MediaContent, now: f64) -> bool {
    if !media.spoiler {
        return false;
    }
    matches!(
        crate::ui::components::spoiler::reveal_phase(ui.ctx(), spoiler_state_id(msg.id), now),
        crate::ui::components::spoiler::RevealPhase::Revealed
    )
}

/// 剧透揭示状态在 egui 临时数据里的 key（同一条消息共用）。
fn spoiler_state_id(msg_id: i64) -> egui::Id {
    egui::Id::unique(("msg-spoiler-reveal", msg_id))
}

/// 点击闪光的剩余亮度（0..=70），无闪光时 None。
fn flash_alpha(ui: &Ui, msg: &MessageView, now: f64) -> Option<u8> {
    let started = ui
        .ctx()
        .data(|data| data.get_temp::<f64>(egui::Id::unique(("msg-media-flash", msg.id))))?;
    let elapsed = now - started;
    if !(0.0..FLASH_SECS).contains(&elapsed) {
        return None;
    }
    ui.ctx().request_repaint();
    Some(((1.0 - elapsed / FLASH_SECS) * 70.0).round() as u8)
}

// ── caption ────────────────────────────────────────────────

/// caption 正文：画在缩略图 / 宫格下方。
/// 宽度收在媒体宽度内（外层容器用媒体宽度），非空 caption 时外壳已按 Bubble 套气泡。
///
/// 手排 galley 是为了拿到最后一行：观看量 / 时间要能贴在这行的末尾。
fn draw_caption(ui: &mut Ui, msg: &MessageView, caption: &TextContent, width: f32, inset: f32) {
    draw_caption_for(ui, msg.id, caption, width, inset);
}

pub(super) fn draw_caption_for(
    ui: &mut Ui,
    note_id: i64,
    caption: &TextContent,
    width: f32,
    inset: f32,
) {
    // AI 摘要生效时 caption 原位替换为摘要正文：摘要头单独画在图片**上方**
    // （见 `media_bubble_content`），这里只换正文。摘要正文带实体，复用文本消息的
    // 实体排版；原文 caption 只存纯文本。
    if let Some(summary) = super::summary::active_content(ui.ctx(), note_id) {
        let width = width.min(ui.available_width()).max(60.0);
        let inner_width = (width - inset * 2.0).max(60.0);
        ui.add_space(6.0);
        let left = ui.cursor().left();
        let tail = ui
            .horizontal(|ui| {
                ui.add_space(inset.max(0.0));
                super::text::text_body(ui, &summary, inner_width, note_id, true)
            })
            .inner;
        if let Some(tail) = tail {
            super::note_last_line(
                ui.ctx(),
                note_id,
                super::LastLine {
                    end_x: tail.end_x,
                    center_y: tail.center_y,
                    right: left + inner_width,
                },
            );
        }
        return;
    }
    if caption.text.trim().is_empty() {
        return;
    }
    ui.add_space(6.0);
    let width = width.min(ui.available_width()).max(60.0);
    let inner_width = (width - inset * 2.0).max(60.0);
    // 走文本消息的实体排版：caption 是 formattedText，实体里既有粗斜体 / 链接，
    // 也有话题标签的链接蓝。
    let left = ui.cursor().left();
    let tail = ui
        .horizontal(|ui| {
            ui.add_space(inset.max(0.0));
            super::text::text_body(ui, caption, inner_width, note_id, true)
        })
        .inner;
    if let Some(tail) = tail {
        super::note_last_line(
            ui.ctx(),
            note_id,
            super::LastLine {
                end_x: tail.end_x,
                center_y: tail.center_y,
                right: left + inner_width,
            },
        );
    }
}

/// caption 的纯文本 + 实体（相册 / 文件卡 / 单块媒体共用）。
fn caption_text(caption: &str, entities: &[TextEntity]) -> TextContent {
    TextContent {
        text: caption.to_owned(),
        preview: None,
        entities: entities.to_vec(),
    }
}

/// 单条媒体的四角：套气泡时**四角都圆**，与气泡外圆角同心。
///
/// 上缘要让出气泡顶角，下缘同样收口——底边不再把图像像素顶到方角，
/// 带说明文字时图片是一只完整的圆角卡片。不在气泡里的纯媒体同样四角圆。
fn single_media_radii(msg: &MessageView) -> CornerRadius {
    if matches!(msg.shape(), MessageShape::Bubble | MessageShape::Media) {
        // 媒体相对气泡四周各让 2pt；要和外气泡（12pt）同心，内半径就是 10pt。
        CornerRadius::same(BUBBLE_RADIUS.saturating_sub(BUBBLE_MEDIA_INSET_X as u8))
    } else {
        CornerRadius::same(SINGLE_RADIUS)
    }
}

/// 单条媒体的自然显示宽度（无说明文字的媒体气泡按它收缩，避免小图被撑满 70%）。
pub(super) fn natural_width(msg: &MessageView, max_w: f32, factor: f32) -> Option<f32> {
    let MessageContent::Media(media) = &msg.content else {
        return None;
    };
    let max_w = max_w.min(MEDIA_MAX_W * factor).max(48.0);
    let max_w = if media.media == MediaType::Animation {
        max_w.min(GIF_MAX_W)
    } else {
        max_w
    };
    Some(media_box(media, max_w, MEDIA_MAX_H * factor).size.x)
}

/// 单块媒体的显示尺寸 + 预览贴图填充方式。
struct MediaBox {
    size: Vec2,
    fit: Fit,
}

/// 单块媒体的显示盒子。
///
/// 常规图仍按原比例缩进 `max_w × max_h`（[`fit_size`]）；**长截图**（宽/高 <
/// [`LONG_IMAGE_RATIO`]）改用竖直预览框 [`LONG_IMAGE_W`] × [`LONG_IMAGE_H`] 贴顶裁切：
/// 原比例下 1:26 的长截图只有 46pt 宽、却把气泡撑到 340pt 高，消息被拉长且画面糊成
/// 一条；裁切后消息矮一截、截图抬头（页面标题 / 首条消息）清晰可见，点开仍是完整长图。
///
/// 只对静态图片生效：视频 / 动图 / 故事按原比例（裁切封面会误导时长与内容）。
fn media_box(media: &MediaContent, max_w: f32, max_h: f32) -> MediaBox {
    if is_long_image(media) {
        let width = LONG_IMAGE_W.min(max_w).max(1.0);
        let height = (width * LONG_IMAGE_H / LONG_IMAGE_W).min(max_h).max(1.0);
        return MediaBox {
            size: vec2(width.round(), height.round()),
            fit: Fit::CoverTop,
        };
    }
    MediaBox {
        size: fit_size(media.width, media.height, max_w, max_h),
        fit: Fit::Cover,
    }
}

/// 是否长截图（竖长图）：只有静态图片才走裁切预览。
///
/// 1:2 是分界——比它更细的竖图按原比例显示时宽度会掉到 170pt 以下，气泡却仍是
/// 满高，属于「消息被拉长」；方形 / 横图不受影响。
fn is_long_image(media: &MediaContent) -> bool {
    if media.media != MediaType::Photo || media.width <= 0 || media.height <= 0 {
        return false;
    }
    (media.width as f32 / media.height as f32) < LONG_IMAGE_RATIO
}

/// 气泡内 caption 的左右内缩；纯媒体气泡没有 caption，也不会走到这里。
pub(super) fn caption_inset(msg: &MessageView) -> f32 {
    if matches!(msg.shape(), MessageShape::Bubble) {
        // 气泡外圈内缩 2 + 媒体内 caption 再缩 6 = 文字总内缩 8。
        (BUBBLE_TEXT_PAD_X - BUBBLE_MEDIA_INSET_X).max(0.0)
    } else {
        0.0
    }
}

/// 相册整组只显示一条 caption：组内最后一条非空描述。
/// 相册整组只显示一条 caption：组内**最后一条**非空描述。
///
/// 返回带实体的 `TextContent`：相册说明文字同样可能是引用块 / 标签 / 粗体，
/// 只取纯文本会让这些实体消失。
fn album_caption(album: &[&MessageView]) -> TextContent {
    album
        .iter()
        .rev()
        .find_map(|msg| match &msg.content {
            MessageContent::Media(media) if !media.caption.trim().is_empty() => {
                Some(caption_text(&media.caption, &media.caption_entities))
            }
            _ => None,
        })
        .unwrap_or_default()
}

// ── 尺寸与宫格排布 ─────────────────────────────────────────

/// 按原图宽高等比缩到 max_w × max_h 以内；没有宽高时按 4:3 兜底。
/// 小图不放大（scale 上限 1.0，最小边不再抬到 56 之类的固定值）。
fn fit_size(src_w: i32, src_h: i32, max_w: f32, max_h: f32) -> Vec2 {
    let (sw, sh) = if src_w > 0 && src_h > 0 {
        (src_w as f32, src_h as f32)
    } else {
        (4.0, 3.0)
    };
    let scale = (max_w / sw).min(max_h / sh).min(1.0);
    vec2((sw * scale).round().max(1.0), (sh * scale).round().max(1.0))
}

/// 宽高比（宽 / 高）；缺字段时用 4:3，并夹在 1:10…10:1 之间防止极端值把宫格压扁。
fn media_ratio(media: &MediaContent) -> f32 {
    if media.width > 0 && media.height > 0 {
        (media.width as f32 / media.height as f32).clamp(0.1, 10.0)
    } else {
        FALLBACK_RATIO
    }
}

/// 马赛克布局的最小格宽 / 最小格高（布局内部常量）。
const MOSAIC_MIN_WIDTH: f64 = 68.0;
const MOSAIC_MIN_HEIGHT: f64 = 81.0;

type CellQuad = [f64; 4];

/// 相册宫格排布（块内局部坐标，原点在左上角）。
///
/// 按各图宽高比决定行数与每行格数，保持传入顺序；同一组照片在宽 / 窄气泡里
/// 使用同一套结构，只做等比缩放。5 张以上以总高接近 `4/3 * 宽度` 为目标挑选
/// 行数组合，而不是强行排成均匀方格；行高下限按候选行的真实最小高度计算。
/// 间距用项目的 `ALBUM_GAP`。
///
/// 先在最宽（[`ALBUM_MAX_W`]）上计算，再缩到实际气泡宽度，避免窗口变窄后
/// 同一相册突然切换成另一种行数布局。
fn album_grid(ratios: &[f32], width: f32) -> Vec<Rect> {
    if ratios.len() < 2 {
        return Vec::new();
    }
    let base = ALBUM_MAX_W as f64;
    let raw = mosaic_layout(ratios, base, base);
    let raw_width = raw
        .iter()
        .map(|cell| cell[0] + cell[2])
        .fold(0.0_f64, f64::max);
    if raw_width <= 0.0 {
        return Vec::new();
    }
    let scale = width.max(1.0) as f64 / raw_width;
    raw.into_iter()
        .map(|[x, y, w, h]| {
            Rect::from_min_size(
                pos2((x * scale) as f32, (y * scale) as f32),
                vec2((w * scale) as f32, (h * scale) as f32),
            )
        })
        .collect()
}

fn mosaic_layout(ratios: &[f32], available_width: f64, available_height: f64) -> Vec<CellQuad> {
    let ratios: Vec<f64> = ratios
        .iter()
        .map(|ratio| (*ratio as f64).max(0.01))
        .collect();
    let count = ratios.len();
    if count < 2 {
        return Vec::new();
    }
    let proportions: String = ratios
        .iter()
        .map(|ratio| {
            if *ratio > 1.2 {
                'w'
            } else if *ratio < 0.8 {
                'n'
            } else {
                'q'
            }
        })
        .collect();
    let force_calc = ratios.iter().any(|ratio| *ratio > 2.0);
    let average = (1.0 + ratios.iter().sum::<f64>()) / count as f64;
    let max_aspect = available_width / available_height.max(1.0);

    if !force_calc {
        match count {
            2 => {
                return mosaic_two(
                    &ratios,
                    &proportions,
                    average,
                    max_aspect,
                    available_width,
                    available_height,
                )
            }
            3 => return mosaic_three(&ratios, &proportions, available_width, available_height),
            4 => return mosaic_four(&ratios, &proportions, available_width, available_height),
            _ => {}
        }
    }
    if force_calc || count >= 5 {
        let cropped: Vec<f64> = ratios
            .iter()
            .map(|ratio| {
                let cropped = if average > 1.1 {
                    ratio.max(1.0)
                } else {
                    ratio.min(1.0)
                };
                cropped.clamp(0.66667, 1.7)
            })
            .collect();
        return mosaic_complex(&cropped, available_width, average);
    }
    Vec::new()
}

fn mosaic_two(
    ratios: &[f64],
    proportions: &str,
    average: f64,
    max_aspect: f64,
    width: f64,
    height: f64,
) -> Vec<CellQuad> {
    let spacing = ALBUM_GAP as f64;
    if proportions == "ww" && average > 1.4 * max_aspect && (ratios[1] - ratios[0]).abs() < 0.2 {
        let height = ((width / ratios[0])
            .min(width / ratios[1])
            .min((height - spacing) * 0.5))
        .floor()
        .max(1.0);
        return vec![
            [0.0, 0.0, width, height],
            [0.0, height + spacing, width, height],
        ];
    }
    if matches!(proportions, "ww" | "qq") {
        let cell = (width - spacing) * 0.5;
        let height = ((cell / ratios[0]).min(cell / ratios[1]).min(height))
            .floor()
            .max(1.0);
        return vec![
            [0.0, 0.0, cell, height],
            [cell + spacing, 0.0, cell, height],
        ];
    }
    let second = (0.5 * (width - spacing))
        .min(((width - spacing) / ratios[0] / (1.0 / ratios[0] + 1.0 / ratios[1])).round())
        .floor()
        .max(1.0);
    let first = (width - second - spacing).max(1.0);
    let height = ((first / ratios[0]).min(second / ratios[1]))
        .round()
        .min(height)
        .floor()
        .max(1.0);
    vec![
        [0.0, 0.0, first, height],
        [first + spacing, 0.0, second, height],
    ]
}

fn mosaic_three(ratios: &[f64], proportions: &str, width: f64, height: f64) -> Vec<CellQuad> {
    let spacing = ALBUM_GAP as f64;
    if proportions.starts_with('n') {
        let first_height = height;
        let third_height = ((height - spacing) * 0.5)
            .min((ratios[1] * (width - spacing) / (ratios[2] + ratios[1]).max(0.01)).round())
            .max(1.0);
        let second_height = (first_height - third_height - spacing).max(1.0);
        let right_width = MOSAIC_MIN_WIDTH.max(
            ((width - spacing) * 0.5)
                .min(
                    (third_height * ratios[2])
                        .min(second_height * ratios[1])
                        .round(),
                )
                .max(1.0),
        );
        let left_width = (first_height * ratios[0])
            .round()
            .min(width - spacing - right_width)
            .max(1.0);
        vec![
            [0.0, 0.0, left_width, first_height],
            [left_width + spacing, 0.0, right_width, second_height],
            [
                left_width + spacing,
                second_height + spacing,
                right_width,
                third_height,
            ],
        ]
    } else {
        let first_height = (width / ratios[0])
            .min((height - spacing) * 0.66)
            .floor()
            .max(1.0);
        let half = (width - spacing) * 0.5;
        let second_height = (height - first_height - spacing)
            .min((half / ratios[1]).min(half / ratios[2]).round())
            .max(1.0);
        vec![
            [0.0, 0.0, width, first_height],
            [0.0, first_height + spacing, half, second_height],
            [half + spacing, first_height + spacing, half, second_height],
        ]
    }
}

fn mosaic_four(ratios: &[f64], proportions: &str, width: f64, height: f64) -> Vec<CellQuad> {
    let spacing = ALBUM_GAP as f64;
    if proportions.starts_with('w') {
        let first_height = (width / ratios[0])
            .min((height - spacing) * 0.66)
            .round()
            .max(1.0);
        let mut lower_height =
            ((width - 2.0 * spacing) / (ratios[1] + ratios[2] + ratios[3]).max(0.01)).round();
        let first_width = ((width - 2.0 * spacing) * 0.4)
            .min(lower_height * ratios[1])
            .max(MOSAIC_MIN_WIDTH);
        let mut last_width = ((width - 2.0 * spacing) * 0.33)
            .max(MOSAIC_MIN_WIDTH)
            .max(lower_height * ratios[3]);
        last_width =
            last_width.min((width - first_width - MOSAIC_MIN_WIDTH - 2.0 * spacing).max(1.0));
        let middle_width = (width - first_width - last_width - 2.0 * spacing).max(1.0);
        lower_height = (height - first_height - spacing)
            .min(lower_height)
            .max(MOSAIC_MIN_HEIGHT);
        vec![
            [0.0, 0.0, width, first_height],
            [0.0, first_height + spacing, first_width, lower_height],
            [
                first_width + spacing,
                first_height + spacing,
                middle_width,
                lower_height,
            ],
            [
                first_width + middle_width + 2.0 * spacing,
                first_height + spacing,
                last_width,
                lower_height,
            ],
        ]
    } else {
        let left_width = (height * ratios[0])
            .round()
            .min((width - spacing) * 0.6)
            .max(1.0);
        let mut right_width = ((height - 2.0 * spacing)
            / (1.0 / ratios[1] + 1.0 / ratios[2] + 1.0 / ratios[3]))
            // 向下取整，否则高图会把前两张撑高、把第三张压成细条。
            .floor()
            .max(1.0);
        let first_height = (right_width / ratios[1]).floor();
        let second_height = (right_width / ratios[2]).floor();
        let third_height = (height - first_height - second_height - 2.0 * spacing).max(1.0);
        right_width = right_width
            .min(width - left_width - spacing)
            .max(MOSAIC_MIN_WIDTH);
        vec![
            [0.0, 0.0, left_width, height],
            [
                left_width + spacing,
                0.0,
                right_width,
                first_height.max(1.0),
            ],
            [
                left_width + spacing,
                first_height + spacing,
                right_width,
                second_height.max(1.0),
            ],
            [
                left_width + spacing,
                first_height + second_height + 2.0 * spacing,
                right_width,
                third_height,
            ],
        ]
    }
}

struct MosaicAttempt {
    lines: Vec<usize>,
    heights: Vec<f64>,
}

fn span_height(ratios: &[f64], width: f64) -> f64 {
    let spacing = ALBUM_GAP as f64;
    let count = ratios.len() as f64;
    let sum: f64 = ratios.iter().sum();
    (width - (count - 1.0) * spacing) / sum.max(0.01)
}

fn push_attempt(attempts: &mut Vec<MosaicAttempt>, ratios: &[f64], width: f64, lines: Vec<usize>) {
    let mut offset = 0usize;
    let mut heights = Vec::with_capacity(lines.len());
    for &count in &lines {
        let end = offset + count;
        heights.push(span_height(&ratios[offset..end], width));
        offset = end;
    }
    attempts.push(MosaicAttempt { lines, heights });
}

/// 5 张以上：按候选行组合打分，目标总高为 `4/3 * 宽度`。
fn mosaic_complex(ratios: &[f64], width: f64, average: f64) -> Vec<CellQuad> {
    let count = ratios.len();
    if count < 2 {
        return Vec::new();
    }
    let spacing = ALBUM_GAP as f64;
    let mut attempts = Vec::new();
    for first in 1..count {
        let second = count - first;
        if first <= 3 && second <= 3 {
            push_attempt(&mut attempts, ratios, width, vec![first, second]);
        }
    }
    let second_limit = if average < 0.85 { 4 } else { 3 };
    for first in 1..count.saturating_sub(1) {
        for second in 1..count - first {
            let third = count - first - second;
            if third >= 1 && first <= 3 && second <= second_limit && third <= 3 {
                push_attempt(&mut attempts, ratios, width, vec![first, second, third]);
            }
        }
    }
    if count >= 4 {
        for first in 1..count.saturating_sub(2) {
            for second in 1..count.saturating_sub(first + 1) {
                for third in 1..count.saturating_sub(first + second) {
                    let fourth = count - first - second - third;
                    if fourth >= 1 && first <= 3 && second <= 3 && third <= 3 && fourth <= 3 {
                        push_attempt(
                            &mut attempts,
                            ratios,
                            width,
                            vec![first, second, third, fourth],
                        );
                    }
                }
            }
        }
    }

    let max_height = (width / 3.0 * 4.0).floor();
    let mut best: Option<&MosaicAttempt> = None;
    let mut best_score = f64::INFINITY;
    for attempt in &attempts {
        let total = spacing * (attempt.heights.len() as f64 - 1.0)
            + attempt
                .heights
                .iter()
                .map(|height| height.floor())
                .sum::<f64>();
        let min_height = attempt
            .heights
            .iter()
            .map(|height| height.floor())
            .fold(f64::INFINITY, f64::min);
        let shrinking = attempt.lines.windows(2).any(|pair| pair[0] > pair[1]);
        let mut score = (total - max_height).abs();
        if min_height < MOSAIC_MIN_WIDTH {
            score *= 1.5;
        }
        if shrinking {
            score *= 1.5;
        }
        if score < best_score {
            best_score = score;
            best = Some(attempt);
        }
    }
    let Some(best) = best else {
        return Vec::new();
    };

    let mut cells = Vec::with_capacity(count);
    let mut index = 0usize;
    let mut y = 0.0_f64;
    for (row, &line_count) in best.lines.iter().enumerate() {
        let line_height = best.heights[row].ceil().max(1.0);
        let mut x = 0.0_f64;
        for _ in 0..line_count {
            let cell_width = (ratios[index] * line_height).ceil().max(1.0);
            cells.push([x, y, cell_width, line_height]);
            x += cell_width + spacing;
            index += 1;
        }
        y += line_height + spacing;
    }
    let mut max_width = 0.0_f64;
    let mut row_start = 0usize;
    for &line_count in &best.lines {
        let last = cells[row_start + line_count - 1];
        max_width = max_width.max(last[0] + last[2]);
        row_start += line_count;
    }
    let mut row_start = 0usize;
    for &line_count in &best.lines {
        let last = row_start + line_count - 1;
        cells[last][2] = (max_width - cells[last][0]).max(cells[last][2]);
        row_start += line_count;
    }
    cells
}

/// 宫格格子的圆角：只有贴着整组外缘的角才圆。
fn cell_radii(block: Rect, cell: Rect, radius: u8) -> CornerRadius {
    const EPS: f32 = 0.75;
    let mut radii = CornerRadius::ZERO;
    let left = (cell.left() - block.left()).abs() <= EPS;
    let top = (cell.top() - block.top()).abs() <= EPS;
    let right = (cell.right() - block.right()).abs() <= EPS;
    let bottom = (cell.bottom() - block.bottom()).abs() <= EPS;
    if left && top {
        radii.nw = radius;
    }
    if right && top {
        radii.ne = radius;
    }
    if left && bottom {
        radii.sw = radius;
    }
    if right && bottom {
        radii.se = radius;
    }
    radii
}

/// 给颜色加 alpha（theme::blend 会丢掉 alpha，覆盖层需要自己带上）。
fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same_ratios(count: usize, ratio: f32) -> Vec<f32> {
        vec![ratio; count]
    }

    fn rows_of(cells: &[Rect]) -> Vec<Vec<&Rect>> {
        let mut rows: Vec<Vec<&Rect>> = Vec::new();
        for cell in cells {
            match rows.last_mut() {
                Some(row) if (row[0].top() - cell.top()).abs() < 0.75 => row.push(cell),
                _ => rows.push(vec![cell]),
            }
        }
        rows
    }

    #[test]
    fn fit_size_keeps_aspect_and_never_upscales() {
        let wide = fit_size(1200, 800, 460.0, 340.0);
        assert!(wide.x <= 460.0 && wide.y <= 340.0, "{wide:?}");
        assert!((wide.x / wide.y - 1.5).abs() < 0.02, "{wide:?}");
        // 小图不放大
        assert_eq!(fit_size(40, 30, 460.0, 340.0), vec2(40.0, 30.0));
        // 缺宽高按 4:3 兜底
        let fallback = fit_size(0, 0, 400.0, 340.0);
        assert!(fallback.x > fallback.y, "{fallback:?}");
    }

    /// 长截图走裁切预览：竖卡片 240×320、贴顶裁切；其它图仍是等比 fit。
    ///
    /// 消息被拉长，画面糊成一条看不见内容。
    #[test]
    fn long_screenshot_uses_cropped_card() {
        let mut media = MediaContent {
            media: MediaType::Photo,
            width: 1170,
            height: 5000,
            ..Default::default()
        };
        assert!(is_long_image(&media));
        let boxed = media_box(&media, 460.0, MEDIA_MAX_H);
        assert_eq!(boxed.size, vec2(LONG_IMAGE_W, LONG_IMAGE_H));
        assert_eq!(boxed.fit, Fit::CoverTop, "长截图必须从顶部开始露");
        assert!(boxed.size.y < MEDIA_MAX_H, "裁切预览要比原比例矮");

        // 窄窗口：宽度跟着可用宽收缩，高度保持 4:3。
        let narrow = media_box(&media, 180.0, MEDIA_MAX_H);
        assert_eq!(narrow.size.x, 180.0);
        assert!((narrow.size.y - 240.0).abs() < 0.5, "{:?}", narrow.size);

        // 不算长图的竖图（1:1.5）保持等比 fit，不裁切。
        media.width = 300;
        media.height = 450;
        assert!(!is_long_image(&media));
        let plain = media_box(&media, 460.0, MEDIA_MAX_H);
        assert_eq!(plain.fit, Fit::Cover);
        assert!((plain.size.x / plain.size.y - 300.0 / 450.0).abs() < 0.02);

        // 视频 / 动图即使很细也不裁切（裁封面会误导时长与内容）。
        media.width = 300;
        media.height = 3000;
        media.media = MediaType::Video;
        assert!(!is_long_image(&media));
        assert_eq!(media_box(&media, 460.0, MEDIA_MAX_H).fit, Fit::Cover);
        media.media = MediaType::Animation;
        assert!(!is_long_image(&media));

        // 宽高未知时不判长图（缺字段按 4:3 兜底）。
        media.media = MediaType::Photo;
        media.width = 0;
        media.height = 0;
        assert!(!is_long_image(&media));
    }

    #[test]
    fn album_two_and_three_match_web_geometry() {
        // 两张竖图：左右并排、等高
        let two = album_grid(&same_ratios(2, 0.75), ALBUM_MAX_W);
        assert_eq!(two.len(), 2);
        assert!((two[1].left() - two[0].right() - ALBUM_GAP).abs() < 0.01);
        assert!((two[0].height() - two[1].height()).abs() < 0.01);
        // 三张竖图：左一通高、右两张上下叠（首张为竖图分支）
        let three = album_grid(&same_ratios(3, 0.75), ALBUM_MAX_W);
        assert_eq!(three.len(), 3);
        assert!(three[0].height() > three[1].height());
        assert!((three[0].bottom() - three[2].bottom()).abs() < 0.01);
        assert!((three[1].height() - three[2].height()).abs() < 0.01);
        assert!((three[1].left() - three[0].right() - ALBUM_GAP).abs() < 0.01);
        // 三张横图：上一条宽图 + 下两张（默认分支）
        let wide = album_grid(&same_ratios(3, 1.5), ALBUM_MAX_W);
        assert!((wide[0].width() - ALBUM_MAX_W).abs() < 0.01);
        assert!((wide[1].top() - wide[2].top()).abs() < 0.01);
    }

    #[test]
    fn album_four_uses_one_large_left_three_stacked_right() {
        let four = album_grid(&same_ratios(4, 1.0), ALBUM_MAX_W);
        assert_eq!(four.len(), 4);
        // 四张方图走 1+3 马赛克：左侧一张通高，右侧三张上下叠放，不再硬排成 2x2。
        assert!(four[0].height() > four[1].height() * 2.0, "{four:?}");
        assert!(four[0].width() > four[1].width() * 1.5, "{four:?}");
        assert!((four[1].left() - four[2].left()).abs() < 0.01);
        assert!((four[2].left() - four[3].left()).abs() < 0.01);
        assert!(four[2].top() > four[1].bottom());
        assert!(four[3].top() > four[2].bottom());
        assert!((four[0].bottom() - four[3].bottom()).abs() < 0.05);
    }

    #[test]
    fn album_four_landscape_uses_top_row_and_three_below() {
        let four = album_grid(&same_ratios(4, 1.5), ALBUM_MAX_W);
        assert_eq!(four.len(), 4);
        assert!((four[0].width() - ALBUM_MAX_W).abs() < 0.01);
        assert_eq!(
            rows_of(&four).iter().map(Vec::len).collect::<Vec<_>>(),
            [1, 3]
        );
        assert!(four[1].top() > four[0].bottom());
        assert!((four[1].top() - four[2].top()).abs() < 0.01);
        assert!((four[2].top() - four[3].top()).abs() < 0.01);
        assert!((four[1].bottom() - four[3].bottom()).abs() < 0.05);
    }

    /// 四图左一通高分支的右列宽度必须向下取整；向上取整会把第三张挤成 10px 高细条。
    #[test]
    fn album_four_left_branch_floors_right_column_width() {
        let cells = album_grid(&[0.5, 0.125, 0.125, 2.0], ALBUM_MAX_W);
        assert_eq!(cells.len(), 4);
        let scale = ALBUM_MAX_W / 285.0;
        assert!(
            (cells[1].height() - 200.0 * scale).abs() < 1.0,
            "{:?}",
            cells[1]
        );
        assert!(
            (cells[3].height() - 26.0 * scale).abs() < 1.0,
            "{:?}",
            cells[3]
        );
        assert!(
            cells[3].height() > 35.0,
            "第三张不能被压成细条：{:?}",
            cells[3]
        );
        assert!((cells[0].bottom() - cells[3].bottom()).abs() < 0.05);
    }

    /// 六张等宽高比的横图正是「我的收藏」里实机复现的相册：
    /// 2x3 均匀网格会让所有图一样大；应按宽高比排成 1+2+3 的非均匀马赛克，
    /// 保持消息顺序（首张通栏，随后两张、三张），窄窗口只等比缩小不改结构。
    #[test]
    fn album_six_landscape_uses_non_uniform_mosaic() {
        for width in [ALBUM_MAX_W, 420.0, 200.0, 100.0, 90.0] {
            let cells = album_grid(&same_ratios(6, 1.5), width);
            assert_eq!(cells.len(), 6);

            let rows = rows_of(&cells);
            let counts: Vec<usize> = rows.iter().map(Vec::len).collect();
            assert_eq!(counts, vec![1, 2, 3], "width={width} cells={cells:?}");

            let scale = width / ALBUM_MAX_W;
            assert!((cells[0].width() - width).abs() < 0.5, "{:?}", cells[0]);
            assert!(
                cells[0].height() > cells[1].height() * 1.8,
                "首张应明显高于第二行：{cells:?}"
            );
            assert!(
                cells[1].height() > cells[3].height() * 1.3,
                "第二行应明显高于第三行：{cells:?}"
            );
            assert!(
                (cells[1].height() - 142.0 * scale).abs() < 1.0,
                "{:?}",
                cells[1]
            );
            assert!(
                (cells[3].height() - 94.0 * scale).abs() < 1.0,
                "{:?}",
                cells[3]
            );

            // 顺序不能被打乱：每一行从左到右、从上到下仍是消息顺序。
            for row in &rows {
                let right = row.iter().map(|cell| cell.right()).fold(0.0_f32, f32::max);
                assert!((right - width).abs() < 0.01, "width={width} row={row:?}");
                for pair in row.windows(2) {
                    assert!(pair[1].left() > pair[0].right());
                }
            }
            assert!(rows[1][0].top() > rows[0][0].bottom());
            assert!(rows[2][0].top() > rows[1][0].bottom());
        }
    }

    #[test]
    fn album_grids_cover_width_without_overlap() {
        for count in 2usize..=10 {
            for ratio in [0.75f32, 1.0, 1.5, 0.56] {
                let cells = album_grid(&same_ratios(count, ratio), ALBUM_MAX_W);
                assert_eq!(cells.len(), count, "count={count} ratio={ratio}");
                for cell in &cells {
                    assert!(cell.width() >= 1.0 && cell.height() >= 1.0);
                    assert!(
                        cell.right() <= ALBUM_MAX_W + 0.01,
                        "count={count} ratio={ratio} cell={cell:?}"
                    );
                }
                // 任意两格不重叠（相邻只留缝隙）
                for (i, a) in cells.iter().enumerate() {
                    for b in cells.iter().skip(i + 1) {
                        let overlap_x = a.right().min(b.right()) - a.left().max(b.left());
                        let overlap_y = a.bottom().min(b.bottom()) - a.top().max(b.top());
                        assert!(
                            overlap_x <= 0.01 || overlap_y <= 0.01,
                            "count={count} ratio={ratio} overlap {a:?} / {b:?}"
                        );
                    }
                }
            }
        }

        for count in 2usize..=10 {
            let ratios: Vec<f32> = (0..count)
                .map(|index| [0.45f32, 0.75, 1.0, 1.5, 2.4][index % 5])
                .collect();
            for width in [90.0f32, 200.0, ALBUM_MAX_W] {
                let cells = album_grid(&ratios, width);
                assert_eq!(cells.len(), count, "mixed count={count} width={width}");
                for cell in &cells {
                    assert!(cell.width() > 0.0 && cell.height() > 0.0);
                    assert!(
                        cell.right() <= width + 0.01,
                        "mixed count={count} width={width} cell={cell:?}"
                    );
                }
                for (i, a) in cells.iter().enumerate() {
                    for b in cells.iter().skip(i + 1) {
                        let overlap_x = a.right().min(b.right()) - a.left().max(b.left());
                        let overlap_y = a.bottom().min(b.bottom()) - a.top().max(b.top());
                        assert!(
                            overlap_x <= 0.01 || overlap_y <= 0.01,
                            "mixed count={count} width={width} overlap {a:?} / {b:?}"
                        );
                    }
                }
            }
        }

        // 非 forceCalc 的混合比例也必须覆盖 2/3/4 图的专用分支。
        let mixed: &[&[f32]] = &[
            &[0.5, 1.5],
            &[0.5, 0.75, 1.5],
            &[1.5, 0.75, 1.5],
            &[1.5, 0.75, 0.75, 0.75],
            &[0.5, 0.125, 0.125, 2.0],
        ];
        for ratios in mixed {
            for width in [90.0f32, 200.0, ALBUM_MAX_W] {
                let cells = album_grid(ratios, width);
                assert_eq!(cells.len(), ratios.len(), "ratios={ratios:?} width={width}");
                let rows = rows_of(&cells);
                for row in rows {
                    let right = row.iter().map(|cell| cell.right()).fold(0.0_f32, f32::max);
                    assert!(
                        (right - width).abs() < 0.01,
                        "ratios={ratios:?} width={width} row={row:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn outer_corners_are_rounded() {
        let block = Rect::from_min_size(Pos2::ZERO, vec2(430.0, 430.0));
        let top_left = Rect::from_min_size(Pos2::ZERO, vec2(214.0, 214.0));
        let radii = cell_radii(block, top_left, ALBUM_RADIUS);
        assert_eq!(
            (radii.nw, radii.ne, radii.sw, radii.se),
            (ALBUM_RADIUS, 0, 0, 0)
        );
        let bottom_right = Rect::from_min_size(pos2(216.0, 216.0), vec2(214.0, 214.0));
        let radii = cell_radii(block, bottom_right, ALBUM_RADIUS);
        assert_eq!(
            (radii.nw, radii.ne, radii.sw, radii.se),
            (0, 0, 0, ALBUM_RADIUS)
        );
    }

    /// 真实排版结果经过缩放后格子是小数坐标，外缘圆角仍必须只落在整组四角。
    #[test]
    fn album_outer_radii_follow_scaled_cells() {
        for width in [ALBUM_MAX_W, 420.0, 200.0, 100.0, 90.0] {
            let cells = album_grid(&same_ratios(6, 1.5), width);
            let height = cells
                .iter()
                .map(|cell| cell.bottom())
                .fold(1.0_f32, f32::max);
            let block = Rect::from_min_size(Pos2::ZERO, vec2(width, height));
            let radii: Vec<_> = cells
                .iter()
                .map(|cell| cell_radii(block, *cell, ALBUM_RADIUS))
                .collect();
            assert_eq!(
                (radii[0].nw, radii[0].ne, radii[0].sw, radii[0].se),
                (ALBUM_RADIUS, ALBUM_RADIUS, 0, 0),
                "width={width}"
            );
            assert_eq!(
                (radii[3].nw, radii[3].ne, radii[3].sw, radii[3].se),
                (0, 0, ALBUM_RADIUS, 0),
                "width={width}"
            );
            assert_eq!(
                (radii[4].nw, radii[4].ne, radii[4].sw, radii[4].se),
                (0, 0, 0, 0),
                "width={width}"
            );
            assert_eq!(
                (radii[5].nw, radii[5].ne, radii[5].sw, radii[5].se),
                (0, 0, 0, ALBUM_RADIUS),
                "width={width}"
            );
        }

        let cells = album_grid(&same_ratios(4, 1.0), ALBUM_MAX_W);
        let height = cells
            .iter()
            .map(|cell| cell.bottom())
            .fold(1.0_f32, f32::max);
        let block = Rect::from_min_size(Pos2::ZERO, vec2(ALBUM_MAX_W, height));
        let radii: Vec<_> = cells
            .iter()
            .map(|cell| cell_radii(block, *cell, ALBUM_RADIUS))
            .collect();
        assert_eq!(
            (radii[0].nw, radii[0].ne, radii[0].sw, radii[0].se),
            (ALBUM_RADIUS, 0, ALBUM_RADIUS, 0)
        );
        assert_eq!(
            (radii[1].nw, radii[1].ne, radii[1].sw, radii[1].se),
            (0, ALBUM_RADIUS, 0, 0)
        );
        assert_eq!(
            (radii[3].nw, radii[3].ne, radii[3].sw, radii[3].se),
            (0, 0, 0, ALBUM_RADIUS)
        );
    }

    /// 气泡里的媒体四角都与气泡圆角同心（含带说明文字的情况）；
    /// caption 相对气泡缩 8pt。
    #[test]
    fn bubble_media_rounds_top_corners_and_indents_caption() {
        let mut msg = media_msg(31, MediaType::Photo, 0, false);
        let MessageContent::Media(media) = &mut msg.content else {
            unreachable!();
        };
        media.caption = "说明".to_owned();
        assert_eq!(msg.shape(), MessageShape::Bubble);

        let radii = single_media_radii(&msg);
        let expected = BUBBLE_RADIUS - BUBBLE_MEDIA_INSET_X as u8;
        assert_eq!(
            (radii.nw, radii.ne, radii.sw, radii.se),
            (expected, expected, expected, expected),
            "气泡内媒体四角都要与外气泡同心（用户要求底部也圆角）"
        );
        assert_eq!(
            caption_inset(&msg),
            BUBBLE_TEXT_PAD_X - BUBBLE_MEDIA_INSET_X
        );
        let tile = Rect::from_min_size(Pos2::ZERO, vec2(456.0, 224.0));
        assert_eq!(
            crate::ui::pages::message::media_cache::corner_pcts(tile, radii),
            [9, 9, 9, 9],
            "10pt 内圆角在 224pt 短边上应换算为 9%（四角一致）"
        );

        let MessageContent::Media(media) = &mut msg.content else {
            unreachable!();
        };
        media.caption.clear();
        assert_eq!(msg.shape(), MessageShape::Media);
        // 无说明文字的单条媒体也套气泡（左右上下各 2pt），四角按同心 10pt。
        let inset_radius = BUBBLE_RADIUS - BUBBLE_MEDIA_INSET_X as u8;
        assert_eq!(
            single_media_radii(&msg),
            CornerRadius::same(inset_radius),
            "无说明媒体的气泡四角应与外气泡同心"
        );
        assert_eq!(caption_inset(&msg), 0.0);
    }

    fn media_msg(id: i64, kind: MediaType, album_id: i64, spoiler: bool) -> MessageView {
        let mut msg = MessageView::default();
        msg.id = id;
        msg.accent = (id % 7) as u8;
        msg.content = MessageContent::Media(MediaContent {
            media: kind,
            caption: String::new(),
            width: 1200,
            height: 800,
            duration: if kind == MediaType::Video { 32 } else { 0 },
            file_name: String::new(),
            file_size: 0,
            spoiler,
            album_id,
            photo: None,
            ..Default::default()
        });
        msg
    }

    /// caption 以引用块结尾时，媒体气泡的时间也必须另起一行。
    ///
    /// 图 3 的真实消息是 `messagePhoto.caption`：标签引用占满最后一段，
    /// 旧逻辑的 `LastLine` 让时间停在引用上方。这里直接走 caption 包装层，
    /// 防止以后只改正文路径、漏掉媒体说明。
    #[test]
    fn caption_ending_in_blockquote_does_not_note_inline_tail() {
        let prefix = "资源:\n[#北宇治字幕组]\n剧场版\n标签:\n";
        let quote = "#百合 #原创 #剧场版 #音乐";
        let text = format!("{prefix}{quote}");
        let caption = TextContent {
            text,
            preview: None,
            entities: vec![TextEntity {
                kind: "textEntityTypeBlockQuote".to_owned(),
                offset: prefix.chars().count() as i32,
                length: quote.chars().count() as i32,
                ..Default::default()
            }],
        };

        let mut tail = None;
        egui::__run_test_ui(|ui| {
            ui.set_width(460.0);
            draw_caption_for(ui, 9_901, &caption, 420.0, 8.0);
            tail = super::super::take_last_line(ui.ctx(), 9_901);
        });
        assert!(tail.is_none(), "媒体说明以引用结尾时不能把状态行内联进卡片");
    }

    /// 无头冒烟：真实走一遍 egui 布局 + 网格/图标绘制，确认各分支不 panic、
    /// 返回值正确、非媒体类型不占空间（子部件契约）。
    #[test]
    fn draw_smoke_headless() {
        let photo = media_msg(1, MediaType::Photo, 0, false);
        let video = media_msg(2, MediaType::Video, 0, false);
        let gif = media_msg(3, MediaType::Animation, 0, false);
        let story = media_msg(4, MediaType::Story, 0, false);
        let paid = media_msg(5, MediaType::Paid, 0, false);
        let spoiler = media_msg(6, MediaType::Photo, 0, true);
        let album: Vec<MessageView> = (10..17)
            .map(|id| media_msg(id, MediaType::Photo, 77, id == 12))
            .collect();
        let album_refs: Vec<&MessageView> = album.iter().collect();
        let not_media = MessageView::default();

        let ctx = egui::Context::default();
        let mut drawn = Vec::new();
        let mut heights = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_width(700.0);
                for msg in [&photo, &video, &gif, &story, &paid, &spoiler] {
                    let top = ui.cursor().min.y;
                    drawn.push(draw(ui, msg));
                    heights.push(ui.cursor().min.y - top);
                }
                let top = ui.cursor().min.y;
                drawn.push(draw_album(ui, &album_refs));
                heights.push(ui.cursor().min.y - top);
                let top = ui.cursor().min.y;
                drawn.push(draw(ui, &not_media));
                heights.push(ui.cursor().min.y - top);
                let top = ui.cursor().min.y;
                drawn.push(draw_album(ui, &[]));
                heights.push(ui.cursor().min.y - top);
            });
        });
        // 走一遍三角化：渐变是自建 Mesh，顶点/索引写错的话这里会 panic。
        let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
        // 无头运行时没人消费纹理增量，必须清掉否则 Drop 会 panic。
        output.textures_delta.clear();
        assert!(!primitives.is_empty(), "媒体 / 相册都应产生绘制图元");

        assert!(
            drawn.iter().take(7).all(|hit| *hit),
            "单条媒体 / 相册都应命中并返回 true：{drawn:?}"
        );
        assert!(heights.iter().take(7).all(|height| *height > 0.0));
        assert!(!drawn[7], "非媒体类型必须返回 false");
        assert_eq!(heights[7], 0.0, "非本部件不得占空间");
        assert!(!drawn[8], "空相册必须返回 false");
        assert_eq!(heights[8], 0.0, "空相册不得占空间");
    }

    fn file_msg(id: i64, name: &str, audio: bool, caption: &str, album_id: i64) -> MessageView {
        MessageView {
            id,
            content: MessageContent::File(crate::store::message::FileItem {
                name: name.to_owned(),
                size: 1_024,
                audio,
                caption: caption.to_owned(),
                album_id,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn album_draw_height(album: &[&MessageView]) -> (bool, f32) {
        let ctx = egui::Context::default();
        let mut drawn = false;
        let mut height = 0.0;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_width(700.0);
                let top = ui.cursor().min.y;
                drawn = draw_album(ui, album);
                height = ui.cursor().min.y - top;
            });
        });
        output.textures_delta.clear();
        (drawn, height)
    }

    /// 文件相册不能在相册部件里被过滤成空内容；每条文件卡及其 caption 都要占高度。
    #[test]
    fn file_album_draws_every_member_with_caption() {
        let bare = file_msg(401, "materials.pdf", false, "", 91);
        let captioned = file_msg(402, "recording.m4a", true, "录音也一起放这了", 91);
        let (bare_hit, bare_h) = album_draw_height(&[&bare]);
        let (hit, with_caption_h) = album_draw_height(&[&bare, &captioned]);
        assert!(bare_hit && hit, "文件相册必须命中并返回 true");
        assert!(bare_h > 0.0, "单个文件相册不能占 0 高度");
        assert!(
            with_caption_h > bare_h * 1.5,
            "第二个文件及其 caption 没有参与布局：{bare_h} -> {with_caption_h}"
        );
    }

    /// 文档 / 音频 + 照片的混合相册也走竖排，照片不会因为不是 Media-only 而消失。
    #[test]
    fn mixed_album_keeps_file_and_media_members() {
        let file = file_msg(411, "notes.txt", false, "说明", 92);
        let photo = media_msg(412, MediaType::Photo, 92, false);
        let (hit, height) = album_draw_height(&[&file, &photo]);
        assert!(hit && height > 80.0, "混合相册应有可见内容");
    }

    /// 视频封面没有真实像素时不能铺「头像渐变 + 播放钮」的纯色底，
    /// 必须画成整格闪烁骨架（渐变是自建 Mesh，骨架是 Rect）。
    #[test]
    fn video_without_preview_skips_gradient_tile() {
        let video = media_msg(2, MediaType::Video, 0, false);
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ctx| {
            ctx.set_width(700.0);
            assert!(draw(ctx, &video));
        });
        // 图标贴图本身是 4 顶点四边形的 Mesh；渐变底是「中心 + 圆周采样点」的大 Mesh
        // （> 20 顶点）；气泡顶部圆角遮罩是 18 顶点的小 Mesh，不算渐变底。
        let gradients = output
            .shapes
            .iter()
            .filter(
                |clipped| matches!(&clipped.shape, Shape::Mesh(mesh) if mesh.vertices.len() > 20),
            )
            .count();
        output.textures_delta.clear();
        assert_eq!(gradients, 0, "视频未加载封面时不应画渐变底");
    }

    /// 视频骨架必须铺满整个媒体格，而不是只亮中间的等边方块。
    #[test]
    fn media_skeleton_fills_the_whole_tile() {
        let ctx = egui::Context::default();
        let tile = Rect::from_min_size(Pos2::ZERO, vec2(460.0, 260.0));
        let radii = CornerRadius::same(12);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(500.0, 300.0))),
                ..Default::default()
            },
            |ui| paint_media_skeleton(ui, tile, radii),
        );
        let filled = output.shapes.iter().any(|clipped| {
            matches!(
                &clipped.shape,
                Shape::Rect(shape) if shape.rect == tile && shape.corner_radius == radii
            )
        });
        output.textures_delta.clear();
        assert!(filled, "骨架应覆盖整个 16:9 媒体格");
    }

    /// 气泡圆角遮罩只能补「媒体圆角 → 气泡圆角」之间那一圈，不能越过气泡外圆角。
    ///
    /// 方角点在气泡外圆角**外面**（对角线方向多出 `2 × (√2 - 1) ≈ 2.8pt`），于是
    /// 卡片圆角外侧支出一小截白角，视觉上像是 1px 的方角突出。
    ///
    /// 同时覆盖底部两角：媒体下缘贴着气泡下缘时底部也是圆角，方角会盖住气泡圆弧。
    #[test]
    fn bubble_corner_mask_stays_inside_outer_corner() {
        let ctx = egui::Context::default();
        // 媒体格：气泡内缩 2pt 后 400×260，内圆角 10（气泡 12 - 2）。
        let tile = Rect::from_min_size(Pos2::new(100.0, 50.0), vec2(400.0, 260.0));
        let radii = CornerRadius::same(10);
        let fill = Color32::WHITE;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(700.0, 400.0))),
                ..Default::default()
            },
            |ui| paint_bubble_corner_mask(ui, tile, radii, fill),
        );

        // 气泡外圆角圆心 = 媒体圆角圆心；外半径 = 内半径 + 2。
        let centers = [
            Pos2::new(tile.left() + radii.nw as f32, tile.top() + radii.nw as f32),
            Pos2::new(tile.right() - radii.ne as f32, tile.top() + radii.ne as f32),
            Pos2::new(
                tile.left() + radii.sw as f32,
                tile.bottom() - radii.sw as f32,
            ),
            Pos2::new(
                tile.right() - radii.se as f32,
                tile.bottom() - radii.se as f32,
            ),
        ];
        let outer = radii.nw as f32 + BUBBLE_MEDIA_INSET_X;
        let mut checked = 0;
        for clipped in &output.shapes {
            let Shape::Mesh(mesh) = &clipped.shape else {
                continue;
            };
            assert!(
                mesh.vertices.len() <= 18,
                "圆角遮罩不该退化回大 Mesh：{} 顶点",
                mesh.vertices.len()
            );
            for vertex in &mesh.vertices {
                checked += 1;
                let nearest = centers
                    .iter()
                    .map(|center| (*center - vertex.pos).length())
                    .fold(f32::INFINITY, f32::min);
                assert!(
                    nearest <= outer + 0.5,
                    "遮罩顶点 {:?} 在气泡外圆角之外（{nearest:.2} > {outer:.2}）",
                    vertex.pos
                );
            }
        }
        assert!(checked > 0, "遮罩没有画出任何顶点");
        output.textures_delta.clear();
    }

    #[test]
    fn media_event_queues_are_backward_compatible_and_drain() {
        let ctx = egui::Context::default();
        emit_open(&ctx, 41);
        emit_action(
            &ctx,
            MediaActionEvent::Download {
                message_id: 41,
                file_id: 99,
            },
        );
        assert_eq!(
            take_events(&ctx),
            vec![MediaUiEvent::Open { message_id: 41 }]
        );
        assert_eq!(
            take_action_events(&ctx),
            vec![MediaActionEvent::Download {
                message_id: 41,
                file_id: 99,
            }]
        );
        assert!(take_events(&ctx).is_empty());
        assert!(take_action_events(&ctx).is_empty());
    }

    /// 未下载视频卡片：先显示「时长 / 总大小」，下载中第二行换成字节进度。
    #[test]
    fn video_download_lines_show_size_then_byte_progress() {
        let (top, bottom) = video_download_lines(1420, 254_148_000, None);
        assert_eq!(top.as_deref(), Some("23:40"));
        assert_eq!(bottom.as_deref(), Some("242.4 MB"));

        let (top, bottom) = video_download_lines(1420, 254_148_000, Some((0, 254_148_000)));
        assert_eq!(top.as_deref(), Some("23:40"));
        assert_eq!(bottom.as_deref(), Some("0 KB/242.4 MB"));

        let (_, bottom) = video_download_lines(1420, 0, Some((1024, 254_148_000)));
        assert!(
            bottom
                .as_deref()
                .is_some_and(|line| line.ends_with("/242.4 MB")),
            "未知总大小时用 TDLib 回包的总量：{bottom:?}"
        );

        // 没有时长 / 没有大小：不画空行。
        assert_eq!(video_download_lines(0, 0, None), (None, None));
    }

    /// 左上角下载卡片：未开始点击 = 下载，下载中再点 = 暂停（取消 downloadFile）。
    #[test]
    fn video_chip_click_toggles_download_and_pause() {
        assert_eq!(chip_click_action(false), ChipClick::Download);
        assert_eq!(chip_click_action(true), ChipClick::Pause);
    }

    #[test]
    fn download_state_snapshot_round_trips_and_clears() {
        let ctx = egui::Context::default();
        install_download_state(
            &ctx,
            DownloadUiState {
                progress: HashMap::from([(7, (10_i64, 100_i64))]),
                style: crate::settings::LoadingStyle::Ring2,
            },
        );
        let state = download_ui_state(&ctx).expect("下载快照应可读回");
        assert_eq!(state.progress.get(&7).copied(), Some((10, 100)));

        install_download_state(&ctx, DownloadUiState::default());
        assert!(download_ui_state(&ctx).is_none());
    }

    #[test]
    fn video_progress_uses_only_real_playback_snapshot() {
        let ctx = egui::Context::default();
        let msg = media_msg(77, MediaType::Video, 0, false);
        let MessageContent::Media(media) = &msg.content else {
            unreachable!();
        };
        crate::ui::pages::message::playback::set(&ctx, None);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                assert_eq!(video_progress(ui, &msg, media, 1.0), None);
            });
        });
        output.textures_delta.clear();

        crate::ui::pages::message::playback::set(
            &ctx,
            Some(crate::ui::pages::message::playback::Snapshot {
                message_id: 77,
                playing: true,
                position_ms: 2_500,
                duration_ms: 10_000,
            }),
        );
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let bar = video_progress(ui, &msg, media, 1.0).expect("有播放快照时要有进度条");
                assert!(bar.playing);
                assert!(
                    (bar.progress - 0.25).abs() < f32::EPSILON,
                    "{}",
                    bar.progress
                );
                assert!(bar.buffered.is_empty(), "整段已下载 / 未知文件不画缓冲区间");
            });
        });
        output.textures_delta.clear();
    }
}
