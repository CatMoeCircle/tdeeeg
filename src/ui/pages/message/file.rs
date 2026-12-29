//! 文件 / 音频（messageDocument / messageAudio）。
//!
//! - 文档（audio = false）：40px 圆角图标块 + 文件名（超长省略）
//!   + 「扩展名 · 大小」+ 右侧下载图标。图标/底色按扩展名区分
//!     （FileText / Image / Video / Music）。
//!     相册成员不再在图标块后垫错位底：相册已按竖排逐条排列，每张卡都垫一层会在
//!     图标左侧 / 下方多出半透明的虚边，和单文件卡的硬边不一致。
//! - 音频（audio = true）：44px 圆形封面（悬停盖黑罩并显示 Play/Pause）
//!   + 标题（当前曲目用品牌色，用 0.35pt 偏移叠画模拟半粗）
//!   + 表演者（当前曲目换成带回缓冲底色的进度条）+「时长 · 大小」/「已播 / 总时长」
//!   + 未完成下载时封面右下角显示 16px 下载 / 重试角标；已落地后不再显示。
//!
//! 播放状态只读 App 的真实 Snapshot（语音/视频走 GStreamer，普通音乐走统一播放器）；没有真实会话时不会按墙钟伪造进度。
//! 文档缩略图 / 音频封面复用媒体缓存与 avatars 下载队列，下载 / 失败 / 重试状态在卡内展示。
//!
//! 布局注意：出站消息的气泡内容区是 right_to_left 布局，直接 ui.horizontal 会继承
//! 反方向布局并按 available_width 铺满整条气泡（460）。所以这里一律用
//! allocate_ui_with_layout(固定宽度, 显式 LTR) + 量出来的文本列宽，卡片宽度由内容决定。
//!
//! 契约见 ui/message/mod.rs 模块文档：命中本部件负责的类型时绘制并返回 true。

use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Galley, Layout, Pos2, Rect, Sense, Stroke, Ui,
    Vec2,
};

use crate::store::message::{FileItem, MessageContent, MessageView};
use crate::theme;
use crate::ui::components::icons::{self, Icon};

use super::file_size_text;

/// 文档图标块边长 40pt。
const DOC_ICON: f32 = 40.0;
/// 音频封面直径 44pt。
const AUDIO_COVER: f32 = 44.0;
/// 文档文本列最小宽度（保证短文件名也有卡片感，文件区最小 268px）。
const TEXT_MIN: f32 = 190.0;
/// 音频文本列最小宽度：音频卡最小 268px（扣掉气泡左右内边距约 16，再扣封面与间距）。
const AUDIO_TEXT_MIN: f32 = 210.0;
/// 文本列最大宽度（超出用省略号）。
const TEXT_MAX: f32 = 300.0;
/// 整卡宽度上限：不让文件卡把气泡拉满（文件区最大 430，这里按 320 收口）。
const CARD_MAX: f32 = 320.0;
/// 图标与文本之间 10pt。
const GAP: f32 = 10.0;
/// 文本与右侧下载图标之间。
const DL_GAP: f32 = 6.0;
/// 文档下载图标边长 16pt。
const DL_W: f32 = 16.0;
/// 音频封面右下下载角标直径 16pt。
const BADGE: f32 = 16.0;
/// 标题字号（用 13.5 保持列表观感一致）。
const TITLE_SIZE: f32 = 13.5;
/// 文档副行字号。
const META_SIZE: f32 = 11.5;
/// 音频表演者字号。
const ARTIST_SIZE: f32 = 12.0;
/// 音频状态行字号 10pt。
const STATUS_SIZE: f32 = 10.0;
/// 音频第二行的行高（6pt 轨道 ≈ 22pt）。
const ROW_H: f32 = 22.0;
/// 标题行 / 状态行的固定行高（用固定矩形摆放，保证封面与三行文本严格居中对齐）。
const TITLE_H: f32 = 19.0;
const STATUS_H: f32 = 14.0;
/// 音频文本块总高：标题 + 表演者（或进度条）+ 状态行 + 固定间距。
const TEXT_H: f32 = TITLE_H + 2.0 + ROW_H + 1.0 + STATUS_H;
/// 进度条轨道静止 / 悬停厚度。
const BAR_TRACK: f32 = 4.0;
const BAR_TRACK_HOVER: f32 = 6.0;
/// 演示态「已缓存」超前量（相对总时长）：让进度条带着一段浅色缓冲底。
const BUFFER_AHEAD: f32 = 0.22;

/// 音频卡向 App 输出的交互事件。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AudioUiEvent {
    Toggle {
        message_id: u64,
    },
    Seek {
        message_id: u64,
        ratio: f32,
    },
    /// 富文本语音块：`source_key` 是该块的稳定 key，`file_id` 让 App 回到富消息数据里
    /// 取文件大小 / 本地路径；一条消息里的多条语音不能共用同一个来源。
    ToggleRichVoice {
        message_id: u64,
        source_key: u64,
        file_id: i32,
    },
}

/// 把一条音频交互事件放入本帧队列；App 在 UI 桥接处统一取走。
pub fn emit_audio_event(ctx: &egui::Context, event: AudioUiEvent) {
    ctx.data_mut(|data| {
        let mut events = data
            .get_temp::<Vec<AudioUiEvent>>(egui::Id::unique("tdeeeg-audio-events"))
            .unwrap_or_default();
        events.push(event);
        data.insert_temp(egui::Id::unique("tdeeeg-audio-events"), events);
    });
    ctx.request_repaint();
}

pub fn take_events(ctx: &egui::Context) -> Vec<AudioUiEvent> {
    ctx.data_mut(|data| {
        data.remove_temp::<Vec<AudioUiEvent>>(egui::Id::unique("tdeeeg-audio-events"))
            .unwrap_or_default()
    })
}

pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    let MessageContent::File(item) = &msg.content else {
        return false;
    };
    let width = card(ui, msg, item, None);
    // 文件永远是普通气泡（Shape::Bubble），气泡外框已留 8pt；caption 与卡片左缘对齐，
    // 不能再按媒体气泡的 2+6 缩进，否则文案会比文件卡多缩 6pt。
    // caption 带实体（粗体 / 链接 / 引用块 / 话题标签），不能只传纯文本。
    let caption = crate::store::message::TextContent {
        text: item.caption.clone(),
        preview: None,
        entities: item.caption_entities.clone(),
    };
    let _ = super::media::draw_caption_for(ui, msg.id, &caption, width, 0.0);
    true
}

/// 相册竖排时的统一文件卡宽度。
pub(super) fn stacked_width(ui: &Ui) -> f32 {
    (TEXT_MIN + DOC_ICON + GAP + DL_GAP + DL_W)
        .clamp(AUDIO_TEXT_MIN + AUDIO_COVER + GAP, CARD_MAX)
        .min(ui.available_width())
}

/// 文件 / 音频卡本体；返回卡片实际宽度。`fixed_width` 为 Some 时按相册列宽铺满。
pub(super) fn card(
    ui: &mut Ui,
    msg: &MessageView,
    item: &FileItem,
    fixed_width: Option<f32>,
) -> f32 {
    if item.audio {
        audio(ui, msg, item, fixed_width)
    } else {
        document(ui, msg, item, fixed_width)
    }
}

// ── 文档卡 ──────────────────────────────────────────────────

/// messageDocument：缩略图 / 图标块 + 文件名 + 状态 + 下载 / 打开 / 重试入口。
fn document(ui: &mut Ui, msg: &MessageView, item: &FileItem, fixed_width: Option<f32>) -> f32 {
    use super::media::{download_state, emit_action, paint, request, LoadState, MediaActionEvent};

    let fallback_name = crate::i18n::tr("File", "FilesDataUsage");
    let name = if item.name.trim().is_empty() {
        fallback_name.as_str()
    } else {
        item.name.trim()
    };
    let kind = doc_kind(name);
    let tone = doc_tone(kind);
    let state = download_state(item.file_id, item.local_path.as_deref());
    let mut meta = file_meta(item);
    match state {
        LoadState::Pending => {
            meta.push_str(" · ");
            meta.push_str(&crate::i18n::tr("Downloading", "Downloading"));
        }
        LoadState::Failed => {
            meta.push_str(" · ");
            meta.push_str(&crate::i18n::tr("DownloadFailed", "own.overlays.failed"));
        }
        LoadState::Ready => {
            meta.push_str(" · ");
            meta.push_str(&crate::i18n::tr("Downloaded", "已下载"));
        }
        _ => {}
    }
    let name_w = text_width(ui, name, TITLE_SIZE, crate::theme::TextWeight::Medium);
    let meta_w = text_width(ui, &meta, META_SIZE, crate::theme::TextWeight::Regular);
    let col_w = name_w.max(meta_w).clamp(TEXT_MIN, TEXT_MAX);
    let fixed = DOC_ICON + GAP + DL_GAP + DL_W;
    let card_w = fixed_width
        .unwrap_or_else(|| (fixed + col_w).min(CARD_MAX))
        .min(ui.available_width());
    let col_w = (card_w - fixed).max(80.0);
    let tint = 0.16 + 0.02 * (msg.accent % 4) as f32;
    let msg_id = msg.id.max(0) as u64;
    // 先把整行高度定下来：横向布局如果先放 40pt 图标、再被两行文字撑高，
    // 图标只会居中在前 40pt 里，视觉上明显偏高。固定行高后图标 / 文字 /
    // 下载按钮都按同一条垂直中线对齐。
    let title_h = layout_single(ui, name, TITLE_SIZE, Color32::PLACEHOLDER, col_w)
        .size()
        .y;
    let meta_h = layout_single(ui, &meta, META_SIZE, Color32::PLACEHOLDER, col_w)
        .size()
        .y;
    let text_h = title_h + 2.0 + meta_h;
    let row_h = DOC_ICON.max(text_h);
    ui.allocate_ui_with_layout(
        Vec2::new(card_w, row_h),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_width(card_w);
            ui.set_height(row_h);
            ui.spacing_mut().item_spacing.x = 0.0;
            let (icon_rect, icon_resp) =
                ui.allocate_exact_size(Vec2::splat(DOC_ICON), Sense::click());
            let icon_resp = icon_resp.on_hover_cursor(CursorIcon::PointingHand);
            // 单文件 / 相册成员统一只画一块实心圆角底：相册是竖排列表，逐条垫
            // 「错位底」会在图标左侧与下方露出两层半透明圆角，看着像虚化/重影。
            ui.painter().rect_filled(
                icon_rect,
                CornerRadius::same(8),
                theme::blend(theme::card_bg(), tone, tint),
            );
            let preview = paint(
                ui,
                icon_rect,
                item.file_id,
                item.local_path.as_deref(),
                item.thumb.as_ref(),
                CornerRadius::same(18),
                kind == DocKind::Image
                    && matches!(extension(name).as_deref(), Some("png" | "jpg" | "jpeg")),
                crate::tdlib::queue::Priority::Normal,
            );
            if !preview.painted {
                let icon = if preview.state == LoadState::Failed {
                    Icon::AlertTriangle
                } else {
                    doc_icon(kind)
                };
                icons::paint(
                    ui,
                    icon,
                    Rect::from_center_size(icon_rect.center(), Vec2::splat(20.0)),
                    tone,
                );
            }
            if icon_resp.clicked() {
                emit_action(
                    ui.ctx(),
                    MediaActionEvent::OpenFile {
                        message_id: msg_id,
                        file_id: item.file_id,
                    },
                );
            }

            ui.add_space(GAP);
            // 文字列必须带上真实高度：高度 0 的横向子项会先按 0 居中、
            // 内容再向下长，导致整列文字比图标低半行。
            ui.allocate_ui_with_layout(
                Vec2::new(col_w, text_h),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(col_w);
                    ui.set_height(text_h);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    paint_line(ui, name, TITLE_SIZE, theme::text_primary(), true, col_w);
                    paint_line(ui, &meta, META_SIZE, theme::text_muted(), false, col_w);
                },
            );

            ui.add_space(DL_GAP);
            let (dl, resp) = ui.allocate_exact_size(Vec2::splat(DL_W), Sense::click());
            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
            if resp.hovered() {
                ui.painter().rect_filled(
                    dl.expand(4.0),
                    CornerRadius::same(6),
                    theme::notice_surface(),
                );
            }
            if resp.clicked() {
                match state {
                    LoadState::Ready => emit_action(
                        ui.ctx(),
                        MediaActionEvent::OpenFile {
                            message_id: msg_id,
                            file_id: item.file_id,
                        },
                    ),
                    LoadState::Failed => {
                        let _ =
                            request(ui, dl, item.file_id, crate::tdlib::queue::Priority::Normal);
                        emit_action(
                            ui.ctx(),
                            MediaActionEvent::Retry {
                                message_id: msg_id,
                                file_id: item.file_id,
                            },
                        );
                    }
                    LoadState::Idle | LoadState::Unavailable if item.file_id > 0 => {
                        let _ =
                            request(ui, dl, item.file_id, crate::tdlib::queue::Priority::Normal);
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
            let icon = match state {
                // Android 没有可用的文件夹定位入口；已下载只作为状态勾显示，
                // 不再画点击后会失败的文件夹标识。
                LoadState::Ready if cfg!(target_os = "android") => Icon::Check,
                LoadState::Ready => Icon::Folder,
                LoadState::Failed => Icon::RefreshCw,
                LoadState::Pending => Icon::Download,
                _ => Icon::Download,
            };
            icons::paint(
                ui,
                icon,
                dl,
                if resp.hovered() {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                },
            );
            let hint = match state {
                LoadState::Ready => crate::i18n::tr("OpenFile", "OpenFile"),
                LoadState::Failed => crate::i18n::tr("Retry", "Retry"),
                LoadState::Pending => crate::i18n::tr("Downloading", "Downloading"),
                _ => crate::i18n::tr("Download", "DownloadsTabs"),
            };
            let _ = resp.on_hover_text(hint);
        },
    );
    card_w
}

/// 文档副标题：「扩展名 · 大小」（无扩展名时只显示大小）。
fn file_meta(item: &FileItem) -> String {
    let size = if item.size > 0 {
        file_size_text(item.size)
    } else {
        crate::i18n::tr_owned("own.message.unknown_size").to_owned()
    };
    match extension(&item.name) {
        Some(ext) => format!("{} · {}", ext.to_ascii_uppercase(), size),
        None => size,
    }
}

/// 小写扩展名（1..=6 位字母数字）；没有合法扩展名返回 None。
fn extension(name: &str) -> Option<String> {
    let (_, ext) = name.rsplit_once('.')?;
    let ext = ext.trim();
    if ext.is_empty() || ext.len() > 6 || !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// 文档类型：这里按扩展名区分以便列表易读）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DocKind {
    File,
    Image,
    Video,
    Music,
}

fn doc_kind(name: &str) -> DocKind {
    match extension(name).as_deref() {
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "heic" | "svg" | "tif" | "tiff") => {
            DocKind::Image
        }
        Some("mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "flv" | "wmv") => DocKind::Video,
        Some("mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" | "wma") => DocKind::Music,
        _ => DocKind::File,
    }
}

fn doc_icon(kind: DocKind) -> Icon {
    match kind {
        DocKind::File => Icon::FileText,
        DocKind::Image => Icon::Image,
        DocKind::Video => Icon::Video,
        DocKind::Music => Icon::Music,
    }
}

/// 文档类型色：全部由主题色 / 语义色插值得出，不写死色值。
/// 图片沿用品牌蓝，视频偏红紫、音频偏青绿。
fn doc_tone(kind: DocKind) -> Color32 {
    match kind {
        DocKind::File | DocKind::Image => theme::brand(),
        DocKind::Video => theme::blend(theme::brand(), theme::error(), 0.5),
        DocKind::Music => theme::blend(theme::brand(), theme::ONLINE_GREEN, 0.55),
    }
}

// ── 音频卡 ──────────────────────────────────────────────────

/// 音频封面右下角角标：已下载完成不显示；其它状态保留下载 / 重试入口。
fn audio_badge_icon(state: super::media::LoadState) -> Option<Icon> {
    match state {
        super::media::LoadState::Ready => None,
        super::media::LoadState::Failed => Some(Icon::RefreshCw),
        super::media::LoadState::Pending
        | super::media::LoadState::Idle
        | super::media::LoadState::Unavailable => Some(Icon::Download),
    }
}

/// messageAudio：真实圆形封面 + 标题 + 表演者 / GStreamer 进度 + 下载状态。
pub(super) fn audio(
    ui: &mut Ui,
    msg: &MessageView,
    item: &FileItem,
    fixed_width: Option<f32>,
) -> f32 {
    use super::media::{download_state, emit_action, paint, request, LoadState, MediaActionEvent};

    let msg_id = msg.id.max(0) as u64;
    let now = ui.input(|i| i.time);
    let state = audio_state(ui.ctx(), now, msg_id, item.duration);
    let file_state = download_state(item.file_id, item.local_path.as_deref());
    let title = crate::i18n::tr_owned(audio_title(item));
    let performer = crate::i18n::tr_owned(audio_performer(item));
    let meta = audio_meta(item);
    let total = if item.duration > 0 {
        fmt_clock(item.duration as f32)
    } else {
        "0:00".to_owned()
    };
    let played = format!("{} / {}", fmt_clock(state.elapsed), total);
    let mut status = if state.current { played } else { meta.clone() };
    if !state.current {
        match file_state {
            LoadState::Pending => {
                status.push_str(" · ");
                status.push_str(&crate::i18n::tr("Downloading", "Downloading"));
            }
            LoadState::Failed => {
                status.push_str(" · ");
                status.push_str(&crate::i18n::tr("DownloadFailed", "own.overlays.failed"));
            }
            _ => {}
        }
    }

    let title_w = text_width(ui, &title, TITLE_SIZE, crate::theme::TextWeight::Medium);
    let artist_w = text_width(
        ui,
        &performer,
        ARTIST_SIZE,
        crate::theme::TextWeight::Regular,
    );
    let status_w = text_width(ui, &status, STATUS_SIZE, crate::theme::TextWeight::Regular);
    let col_w = title_w
        .max(artist_w)
        .max(status_w)
        .clamp(AUDIO_TEXT_MIN, TEXT_MAX);
    let fixed = AUDIO_COVER + GAP;
    let card_w = fixed_width
        .unwrap_or_else(|| (fixed + col_w).min(CARD_MAX))
        .min(ui.available_width());
    let col_w = (card_w - fixed).max(80.0);
    let title_color = if state.current {
        theme::brand()
    } else {
        theme::text_primary()
    };

    let row_h = AUDIO_COVER.max(TEXT_H);
    let (row, _) = ui.allocate_exact_size(Vec2::new(card_w, row_h), Sense::hover());
    let cover = Rect::from_min_size(
        Pos2::new(row.left(), row.center().y - AUDIO_COVER * 0.5),
        Vec2::splat(AUDIO_COVER),
    );
    let resp = ui
        .interact(
            cover,
            ui.scope_id().with(("msg-audio-cover", msg_id)),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    ui.painter().circle_filled(
        cover.center(),
        AUDIO_COVER * 0.5,
        theme::blend(theme::card_bg(), theme::brand(), 0.18),
    );
    let preview = paint(
        ui,
        cover,
        item.file_id,
        item.local_path.as_deref(),
        item.thumb.as_ref(),
        CornerRadius::same(100),
        false,
        crate::tdlib::queue::Priority::Normal,
    );
    // 只有 minithumbnail 或完全没有内嵌封面时，走 iTunes Search 外部兜底；
    // 有可下载的 album_cover_thumbnail 时以 TDLib 封面为准。
    let audio_title = if item.title.trim().is_empty() {
        item.name.as_str()
    } else {
        item.title.as_str()
    };
    let external_candidate = item.thumb.as_ref().map_or(true, |cover| {
        cover.file_id <= 0 && cover.local_path.is_none()
    });
    if external_candidate {
        let external = crate::ui::components::music_cover::paint_external(
            ui,
            cover,
            &item.performer,
            audio_title,
            100,
        );
        if !external && !preview.painted {
            icons::paint(
                ui,
                Icon::Music,
                Rect::from_center_size(cover.center(), Vec2::splat(20.0)),
                theme::brand(),
            );
        }
    } else if !preview.painted {
        icons::paint(
            ui,
            Icon::Music,
            Rect::from_center_size(cover.center(), Vec2::splat(20.0)),
            theme::brand(),
        );
    }
    if resp.hovered() || state.playing {
        let alpha = if resp.hovered() { 77 } else { 51 };
        let scrim = Color32::from_black_alpha(alpha);
        ui.painter()
            .circle_filled(cover.center(), AUDIO_COVER * 0.5, scrim);
        let icon = if state.playing {
            Icon::Pause
        } else {
            Icon::Play
        };
        let icon_rect = Rect::from_center_size(
            cover.center() + Vec2::new(if state.playing { 0.0 } else { 0.5 }, 0.0),
            Vec2::splat(20.0),
        );
        icons::paint(ui, icon, icon_rect, theme::contrast_text(scrim));
    }

    let mut badge_clicked = false;
    if let Some(badge_icon) = audio_badge_icon(file_state) {
        let badge_center = Pos2::new(cover.right() - 4.0, cover.bottom() - 4.0);
        let badge_rect = Rect::from_center_size(badge_center, Vec2::splat(BADGE));
        let badge_resp = ui
            .interact(
                badge_rect,
                ui.scope_id().with(("msg-audio-download", msg_id)),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        badge_clicked = badge_resp.clicked();
        if badge_clicked {
            match file_state {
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
        ui.painter()
            .circle_filled(badge_center, BADGE * 0.5, theme::card_bg());
        ui.painter()
            .circle_filled(badge_center, BADGE * 0.5 - 2.0, theme::brand());
        icons::paint(
            ui,
            badge_icon,
            Rect::from_center_size(badge_center, Vec2::splat(9.0)),
            theme::on_brand(),
        );
        let hint = match file_state {
            LoadState::Failed => crate::i18n::tr("Retry", "Retry"),
            LoadState::Pending => crate::i18n::tr("Downloading", "Downloading"),
            _ => crate::i18n::tr("Download", "DownloadsTabs"),
        };
        let _ = badge_resp.on_hover_text(hint);
    }
    let toggle = resp.clicked() && !badge_clicked;

    let text_left = cover.right() + GAP;
    let text_top = row.center().y - TEXT_H * 0.5;
    let title_rect = Rect::from_min_size(Pos2::new(text_left, text_top), Vec2::new(col_w, TITLE_H));
    paint_center_line_medium(ui, title_rect, &title, TITLE_SIZE, title_color);
    let artist_rect = Rect::from_min_size(
        Pos2::new(text_left, text_top + TITLE_H + 2.0),
        Vec2::new(col_w, ROW_H),
    );
    if state.current {
        progress_bar(ui, artist_rect, msg_id, item.duration, &state);
    } else {
        paint_center_line(
            ui,
            artist_rect,
            &performer,
            ARTIST_SIZE,
            theme::text_muted(),
        );
    }
    let status_rect = Rect::from_min_size(
        Pos2::new(text_left, text_top + TITLE_H + 2.0 + ROW_H + 1.0),
        Vec2::new(col_w, STATUS_H),
    );
    paint_center_line(ui, status_rect, &status, STATUS_SIZE, theme::text_faint());

    if toggle {
        ui.ctx().data_mut(|data| {
            let mut events = data
                .get_temp::<Vec<AudioUiEvent>>(egui::Id::unique("tdeeeg-audio-events"))
                .unwrap_or_default();
            events.push(AudioUiEvent::Toggle { message_id: msg_id });
            data.insert_temp(egui::Id::unique("tdeeeg-audio-events"), events);
        });
        ui.ctx().request_repaint();
    }
    if state.playing {
        ui.ctx().request_repaint();
    }
    card_w
}

/// 表演者行位置上的进度条（SmoothSlider 的演示版）：
/// 轨道 + 已缓存段 + 已播段；悬停加粗并露出滑块；点击可 seek。
fn progress_bar(ui: &mut Ui, row: Rect, msg_id: u64, duration: i32, state: &AudioState) {
    let width = row.width();
    let resp = ui
        .interact(
            row,
            ui.scope_id().with(("msg-audio-progress", msg_id)),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let thick = if resp.hovered() {
        BAR_TRACK_HOVER
    } else {
        BAR_TRACK
    };
    let track = Rect::from_center_size(row.center(), Vec2::new(width, thick));
    let radius = CornerRadius::same((thick * 0.5) as u8);
    let ratio = if duration > 0 {
        (state.elapsed / duration as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let buffered = (ratio + BUFFER_AHEAD).clamp(0.0, 1.0);
    // 轨道：卡片底色混一点次级文字色（浅色 10% 黑，深色 15% 白）。
    let track_color = theme::blend(theme::card_bg(), theme::text_faint(), 0.28);
    ui.painter().rect_filled(track, radius, track_color);
    if buffered > 0.0 {
        let rect = Rect::from_min_size(track.min, Vec2::new(track.width() * buffered, thick));
        ui.painter().rect_filled(
            rect,
            radius,
            theme::blend(track_color, theme::brand(), 0.30),
        );
    }
    if ratio > 0.0 {
        let rect = Rect::from_min_size(track.min, Vec2::new(track.width() * ratio, thick));
        ui.painter().rect_filled(rect, radius, theme::brand());
    }
    if resp.hovered() {
        let knob = Pos2::new(track.left() + track.width() * ratio, track.center().y);
        ui.painter().circle_filled(knob, 5.0, theme::brand());
        ui.painter().circle_stroke(
            knob,
            5.0,
            Stroke::new(1.5, theme::contrast_text(theme::brand())),
        );
    }
    if resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let seek = ((pos.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0);
            ui.ctx().data_mut(|data| {
                let mut events = data
                    .get_temp::<Vec<AudioUiEvent>>(egui::Id::unique("tdeeeg-audio-events"))
                    .unwrap_or_default();
                events.push(AudioUiEvent::Seek {
                    message_id: msg_id,
                    ratio: seek,
                });
                data.insert_temp(egui::Id::unique("tdeeeg-audio-events"), events);
            });
            ui.ctx().request_repaint();
        }
    }
}

/// 音频播放的演示状态。
#[derive(Debug, Clone, Copy, Default)]
struct AudioState {
    /// 正在播放（到时长自动停止后为 false）
    playing: bool,
    /// 当前曲目（正在播放或暂停中； isCurrentTrack）
    current: bool,
    /// 已播秒数
    elapsed: f32,
}

/// 读取 App/GStreamer 写入的真实播放快照；没有会话时保持静止。
fn audio_state(ctx: &egui::Context, _now: f64, msg_id: u64, _duration: i32) -> AudioState {
    if let Some(real) = super::playback::get(ctx).filter(|state| state.matches(msg_id, msg_id)) {
        return AudioState {
            playing: real.playing,
            current: true,
            elapsed: real.position_ms.max(0) as f32 / 1000.0,
        };
    }
    AudioState::default()
}

// ── 文本工具 ────────────────────────────────────────────────

/// 单行截断文本排版（超宽补省略号，列宽即 max_w）。
fn layout_single(ui: &Ui, text: &str, size: f32, color: Color32, max_w: f32) -> Arc<Galley> {
    layout_single_weighted(
        ui,
        text,
        size,
        color,
        max_w,
        crate::theme::TextWeight::Regular,
    )
}

/// 同 `layout_single`，并指定字重（音频 / 文件标题使用 Medium）。
fn layout_single_weighted(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
    weight: crate::theme::TextWeight,
) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: crate::theme::font(size, weight),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w.max(1.0);
    job.wrap.max_rows = 1;
    // 中文文件名没有空格，按任意字符断行才能正确截断
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    ui.painter().layout_job(job)
}

/// 画一行截断文本并返回行高；medium = true 时用 Medium 字体面（系统没有中黑面时
/// 按 CSS 规则退回常规）。
fn paint_line(ui: &mut Ui, text: &str, size: f32, color: Color32, medium: bool, width: f32) -> f32 {
    let weight = if medium {
        crate::theme::TextWeight::Medium
    } else {
        crate::theme::TextWeight::Regular
    };
    let galley = layout_single_weighted(ui, text, size, color, width, weight);
    let height = galley.size().y;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width.max(1.0), height), Sense::hover());
    ui.painter().galley(rect.min, galley.clone(), color);
    height
}

/// 在固定行高的矩形里垂直居中画一行截断文本（音频表演者行用）。
fn paint_center_line(ui: &Ui, row: Rect, text: &str, size: f32, color: Color32) {
    let galley = layout_single(ui, text, size, color, row.width());
    let pos = Pos2::new(row.left(), row.center().y - galley.size().y * 0.5);
    ui.painter().galley(pos, galley, color);
}

/// 同 paint_center_line，但换到 Medium 字体面（音频标题用）。
fn paint_center_line_medium(ui: &Ui, row: Rect, text: &str, size: f32, color: Color32) {
    let galley = layout_single_weighted(
        ui,
        text,
        size,
        color,
        row.width(),
        crate::theme::TextWeight::Medium,
    );
    let pos = Pos2::new(row.left(), row.center().y - galley.size().y * 0.5);
    ui.painter().galley(pos, galley, color);
}

/// 量单行文本宽度（用于内容驱动的卡片宽度）；字重要和实际绘制一致，否则宽度会差。
fn text_width(ui: &Ui, text: &str, size: f32, weight: crate::theme::TextWeight) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            crate::theme::font(size, weight),
            Color32::PLACEHOLDER,
        )
        .size()
        .x
}

// ── 音频文案 ────────────────────────────────────────────────

/// 音频标题：title 优先，缺省退回去掉扩展名的文件名。
fn audio_title(item: &FileItem) -> &str {
    if !item.title.trim().is_empty() {
        return item.title.trim();
    }
    let name = item.name.trim();
    if name.is_empty() {
        return "SharedMusicTab2";
    }
    name.rsplit_once('.')
        .map(|(stem, _)| stem)
        .filter(|stem| !stem.is_empty())
        .unwrap_or(name)
}

/// 表演者：缺省「未知艺术家」（content.unknownArtist 一致）。
fn audio_performer(item: &FileItem) -> &str {
    if item.performer.trim().is_empty() {
        "未知艺术家"
    } else {
        item.performer.trim()
    }
}

/// 音频副行：「时长 · 大小」；时长缺失时只显示大小。
fn audio_meta(item: &FileItem) -> String {
    let size = if item.size > 0 {
        file_size_text(item.size)
    } else {
        crate::i18n::tr_owned("own.message.unknown_size").to_owned()
    };
    if item.duration > 0 {
        format!("{} · {}", fmt_clock(item.duration as f32), size)
    } else {
        size
    }
}

/// 秒数 → m:ss / h:mm:ss（formatDuration，播放状态行用）。
fn fmt_clock(seconds: f32) -> String {
    let total = if seconds.is_finite() {
        seconds.max(0.0).floor() as i64
    } else {
        0
    };
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}
