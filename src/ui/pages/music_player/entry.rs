//! 紧凑播放入口：会话顶部 bare / 列表顶部 merged / 独立 compact 卡，以及入口内的封面与按钮。

use super::cover::{cache_cover_texture, cover_cache_key, decode_cover, COVER_TEXTURES};
use super::slider::{
    load_scrub_preview, paint_flush_slider, paint_slider, ratio_at_x, store_scrub_preview,
};
use super::state::MusicPlayerState;
use super::types::MusicPlayerEvent;
use super::with_alpha;
use crate::theme;
use crate::ui::components::icons;
use crate::ui::components::widgets;
use eframe::egui;
use eframe::egui::{Color32, CornerRadius, Pos2, Rect, Sense, Ui, Vec2};

/// 紧凑播放入口的三种宿主形态：会话顶部 bare、列表顶部 merged、独立 compact 卡。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicEntryStyle {
    Bare,
    Merged,
    Standalone,
}

impl MusicEntryStyle {
    fn height(self) -> f32 {
        match self {
            // 行高：bare（非 compact）44 / merged（compact dense）41 /
            // Standalone（compact）pt-1 4 + 26.25 + pb-1.5 6 + 进度 2 ≈ 38。
            Self::Bare => 44.0,
            Self::Merged => 41.0,
            Self::Standalone => 38.0,
        }
    }

    fn dense(self) -> bool {
        matches!(self, Self::Bare | Self::Merged)
    }

    fn compact(self) -> bool {
        matches!(self, Self::Merged | Self::Standalone)
    }
}

pub fn entry_height(style: MusicEntryStyle) -> f32 {
    style.height()
}

/// 独立卡左右外边距：与设置菜单卡的 10pt 边线对齐；联系人页的悬浮入口沿用同一缩进。
pub(crate) const STANDALONE_INSET: f32 = 10.0;
/// 独立卡圆角。
pub(crate) const STANDALONE_RADIUS: f32 = 8.0;
/// 独立卡底部进度条静息高度；hover / 拖动时只向上加高。
pub(crate) const STANDALONE_TRACK_H: f32 = 2.4;

/// 入口进度条的轨道矩形（纯几何）。`card` 是卡片自身矩形（已含左右外边距）。
///
/// - Standalone：左右贴齐卡片左右、底边贴齐卡片底边（静息高度 2.4pt，不再有水平内缩）。
/// - Bare / Merged：保持原有内缩（左右各 12pt），仍用卡片底部 3pt 的定位条。
pub(crate) fn entry_track_rect(card: Rect, style: MusicEntryStyle) -> Rect {
    match style {
        MusicEntryStyle::Standalone => Rect::from_min_max(
            Pos2::new(card.left(), card.bottom() - STANDALONE_TRACK_H),
            Pos2::new(card.right(), card.bottom()),
        ),
        MusicEntryStyle::Bare | MusicEntryStyle::Merged => {
            let pad = if style.dense() { 12.0 } else { 8.0 };
            let lift = if style.dense() { 3.0 } else { 2.0 };
            Rect::from_min_max(
                Pos2::new(card.left() + pad, card.bottom() - lift),
                Pos2::new(card.right() - pad, card.bottom()),
            )
        }
    }
}

/// 进度条可点击 / 拖动的热区（纯几何）：向上探出 6pt 便于细轨道命中。
///
/// Standalone 的热区与轨道同宽（卡片左右），并且不越出卡片底边；Bare / Merged 保持
/// 原有「轨道上方探 6pt、总高 9pt」的定位盒。
pub(crate) fn entry_hit_rect(card: Rect, style: MusicEntryStyle) -> Rect {
    let track = entry_track_rect(card, style);
    match style {
        MusicEntryStyle::Standalone => Rect::from_min_max(
            Pos2::new(card.left(), (track.top() - 6.0).max(card.top())),
            Pos2::new(card.right(), card.bottom()),
        ),
        MusicEntryStyle::Bare | MusicEntryStyle::Merged => Rect::from_min_size(
            Pos2::new(track.left(), track.top() - 6.0),
            Vec2::new(track.width(), 9.0),
        ),
    }
}

/// `radius_pct=40` 表示圆角半径取短边的 20%（200 口径），返回 egui 需要的像素圆角。
/// 所有封面来源（TDLib 缩略图、缓存小图、外部兜底、占位）都必须先换算成同一像素值。
pub(super) fn cover_radius(rect: Rect, radius_pct: u8) -> u8 {
    (rect.width().min(rect.height()) * radius_pct as f32 / 200.0)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// 封面优先走项目统一的媒体贴图管线；未下载/解码失败时立即回退，不阻塞播放器。
pub(crate) fn paint_music_cover(
    ui: &Ui,
    rect: Rect,
    cover: Option<&crate::store::models::AvatarPhoto>,
    artist: &str,
    title: &str,
    radius_pct: u8,
    fallback: Color32,
    icon_color: Color32,
    icon_size: f32,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let radius = cover_radius(rect, radius_pct);
    let painted = cover.is_some_and(|cover| {
        // A TDLib file snapshot can outlive its cached path (cache cleanup or account
        // migration). Do not let that stale Some(path) suppress a fresh download.
        let local = crate::ui::pages::message::media_cache::resolve_local(
            cover.file_id,
            cover.local_path.as_deref(),
        );
        if local.is_none() && cover.file_id > 0 {
            crate::ui::components::avatars::request_download(
                cover.file_id,
                crate::tdlib::queue::Priority::Normal,
            );
        }
        crate::ui::pages::message::media_cache::paint(
            ui,
            rect,
            cover.file_id,
            local.as_deref(),
            Some(cover),
            CornerRadius::same(radius),
            true,
            crate::tdlib::queue::Priority::Normal,
        )
        .painted
    });
    if painted {
        // 只有 minithumbnail、没有可下载的 album_cover_thumbnail：仍会继续查 iTunes
        // 高清外部封面到了就覆盖低清占位。
        if cover.is_some_and(|cover| cover.file_id <= 0 && cover.local_path.is_none()) {
            crate::ui::components::music_cover::paint_external(ui, rect, artist, title, radius_pct);
        }
        return;
    }
    // Mini-only audio has no TDLib file/photo identity, so the avatar cache cannot
    // key it. Key its bytes here instead; never share identity 0 between albums.
    if let Some(cover) = cover.filter(|cover| cover.file_id == 0 && cover.id == 0) {
        let key = format!("music-mini-{}", cover_cache_key(cover));
        let cached = COVER_TEXTURES.with(|cache| cache.borrow().get(&key).cloned());
        let texture = cached.unwrap_or_else(|| {
            let texture = decode_cover(cover).map(|image| {
                ui.ctx().load_texture(
                    key.clone(),
                    egui::ColorImage::from_rgba_unmultiplied(
                        [image.width() as usize, image.height() as usize],
                        image.as_raw(),
                    ),
                    egui::TextureOptions::LINEAR,
                )
            });
            cache_cover_texture(key, texture.clone());
            texture
        });
        if let Some(texture) = texture {
            egui::Image::new((texture.id(), rect.size()))
                .corner_radius(radius)
                .paint_at(ui, rect);
            return;
        }
    }
    // 没有 TDLib 内嵌封面时，用 artist + title 走 iTunes Search 外部兜底。
    if cover.is_none()
        && crate::ui::components::music_cover::paint_external(ui, rect, artist, title, radius_pct)
    {
        return;
    }
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(radius), fallback);
    // 封面还在下载 / 解码：在占位底上叠一个指示器，别让用户对着音符图标等。
    // 只有「确实有可下载的封面文件」时才转圈；纯无封面（走外部兜底也没找到）不转。
    let downloading = cover.is_some_and(|cover| {
        cover.file_id > 0
            && crate::store::media_files::get(cover.file_id).is_none()
            && cover.local_path.is_none()
    });
    if downloading {
        let size = (rect.width().min(rect.height()) * 0.42).clamp(14.0, 40.0);
        crate::ui::components::widgets::spinner_at(
            ui,
            Rect::from_center_size(rect.center(), Vec2::splat(size)),
        );
        return;
    }
    icons::paint(
        ui,
        icons::Icon::Music,
        Rect::from_center_size(rect.center(), Vec2::splat(icon_size)),
        icon_color,
    );
}

pub(super) fn paint_equalizer(ui: &Ui, rect: Rect, time: f64) {
    ui.painter()
        .rect_filled(rect, 8, Color32::from_black_alpha(115));
    let heights = [10.0, 14.0, 8.0];
    for (index, base) in heights.into_iter().enumerate() {
        let phase = time * std::f32::consts::TAU as f64 / 0.8 + index as f64 * 0.75;
        let height = base + (phase.sin() * 2.0) as f32;
        let x = rect.center().x + (index as f32 - 1.0) * 4.0;
        ui.painter().rect_filled(
            Rect::from_center_size(
                Pos2::new(x, rect.center().y),
                Vec2::new(2.0, height.clamp(4.0, 14.0)),
            ),
            1.0,
            Color32::WHITE,
        );
    }
}

/// 播放器按钮底色：跟随主题色，但只铺一层半透明，不做实心品牌色。
pub(super) fn button_fill(hovered: bool) -> Color32 {
    with_alpha(theme::brand(), if hovered { 0.30 } else { 0.16 })
}

pub(super) fn icon_button_at(
    ui: &Ui,
    rect: Rect,
    id: egui::Id,
    icon: icons::Icon,
    filled: bool,
    icon_size: f32,
    color: Color32,
) -> egui::Response {
    let response = ui.interact(rect, id, Sense::click());
    if response.hovered() || filled {
        ui.painter().circle_filled(
            rect.center(),
            rect.width() * 0.5,
            if filled {
                button_fill(response.hovered())
            } else {
                theme::list_hover()
            },
        );
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(icon_size)),
        if filled { theme::brand() } else { color },
    );
    response
}

/// 播放键：准备中显示统一加载指示器，避免把「还没出声」画成暂停 / 可暂停。
pub(super) fn play_button_at(
    ui: &Ui,
    rect: Rect,
    id: egui::Id,
    preparing: bool,
    playing: bool,
    filled: bool,
    icon_size: f32,
    color: Color32,
) -> egui::Response {
    if !preparing {
        return icon_button_at(
            ui,
            rect,
            id,
            if playing {
                icons::Icon::Pause
            } else {
                icons::Icon::Play
            },
            filled,
            icon_size,
            color,
        );
    }
    let response = ui.interact(rect, id, Sense::click());
    if response.hovered() || filled {
        ui.painter().circle_filled(
            rect.center(),
            rect.width() * 0.5,
            if filled {
                button_fill(response.hovered())
            } else {
                theme::list_hover()
            },
        );
    }
    widgets::spinner_at(
        ui,
        Rect::from_center_size(rect.center(), Vec2::splat(icon_size.max(12.0))),
    );
    response
}

pub(super) fn truncated_text(
    ui: &mut Ui,
    pos: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_width: f32,
) {
    crate::ui::components::rich_text::paint_inline_preview(
        ui,
        pos,
        text,
        &[],
        size,
        color,
        max_width,
    );
}

pub(super) fn centered_truncated_text(
    ui: &mut Ui,
    center: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_width: f32,
) {
    let measured = crate::ui::components::emoji::measure_text(ui, text, size);
    truncated_text(
        ui,
        Pos2::new(center.x - measured.min(max_width) * 0.5, center.y),
        text,
        size,
        color,
        max_width,
    );
}

/// 紧凑播放入口。正常推进 Ui 光标，消息滚动区/列表会自动让出这一行。
pub fn show_entry(
    ui: &mut Ui,
    state: &mut MusicPlayerState,
    style: MusicEntryStyle,
) -> Vec<MusicPlayerEvent> {
    // App 已在帧首 tick 播放器；入口只消费动作产生的事件，避免每帧重复驱动后端。
    let mut events = state.drain_events();
    let Some(track) = state.current().cloned() else {
        return events;
    };
    let height = style.height();
    // 独立卡（compact 非 dense）自身带 mx-2 mt-1：上方 4pt 外边距由这里给。
    if matches!(style, MusicEntryStyle::Standalone) {
        ui.add_space(4.0);
    }
    // 独立入口左右各缩进 10pt（与设置菜单卡同一条边线）；列表顶部卡里的
    // 合并入口由卡片自身提供水平内边距，这里不额外缩进。分配行与绘制卡片取同样宽度，
    // 后续内容的起点才一致。
    let horizontal_inset = match style {
        MusicEntryStyle::Standalone => STANDALONE_INSET,
        MusicEntryStyle::Merged => 0.0,
        MusicEntryStyle::Bare => 0.0,
    };
    let (outer_rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let rect = outer_rect.shrink2(Vec2::new(horizontal_inset, 0.0));
    let dense = style.dense();
    let compact = style.compact();
    let pad = if dense { 12.0 } else { 8.0 };
    // bare 的分隔线落在 px-3(12) + mx-1(4) = 16；封面紧接其后留 3pt，
    // 不再沿用 web 的 15pt 组合偏移（1 + 左右 margin + gap），否则窄卡片左边空得过多。
    let bare_inset = if matches!(style, MusicEntryStyle::Bare) {
        8.0
    } else {
        0.0
    };
    let top_pad = if dense { 6.0 } else { 4.0 };
    let row_h = height - top_pad - if dense { 7.0 } else { 6.0 };

    if matches!(style, MusicEntryStyle::Standalone) {
        // 底部进度条贴底满宽，底角跟卡片同圆角（见 paint_flush_slider）。
        let radius = STANDALONE_RADIUS;
        crate::ui::components::widgets::glass_shadow(ui, rect, radius);
        ui.painter()
            .rect_filled(rect, radius, theme::glass_surface());
        ui.painter().rect_stroke(
            rect,
            radius,
            egui::Stroke::new(1.0, theme::divider()),
            egui::StrokeKind::Inside,
        );
    } else if matches!(style, MusicEntryStyle::Bare) {
        // w-px h-5 mx-1 分隔线在 px-3 行内距之后。
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(rect.left() + pad + 4.0, rect.center().y - 10.0),
                Vec2::new(1.0, 20.0),
            ),
            0,
            with_alpha(theme::divider(), 0.50),
        );
    }

    let cover = Rect::from_min_size(
        Pos2::new(rect.left() + pad + bare_inset, rect.top() + top_pad),
        Vec2::splat(24.0),
    );
    paint_music_cover(
        ui,
        cover,
        track.cover.as_ref(),
        &track.performer,
        &track.title,
        if dense { 33 } else { 50 },
        theme::blend(theme::card_bg(), theme::text_faint(), 0.12),
        theme::text_faint(),
        14.0,
    );

    let button_y = rect.top() + top_pad + (row_h - 28.0) * 0.5;
    let close_rect = Rect::from_min_size(
        Pos2::new(rect.right() - pad - 24.0, rect.center().y - 12.0),
        Vec2::splat(24.0),
    );
    let next_rect = Rect::from_min_size(
        Pos2::new(close_rect.left() - 6.0 - 28.0, button_y),
        Vec2::splat(28.0),
    );
    let play_rect = Rect::from_min_size(
        Pos2::new(next_rect.left() - 6.0 - 28.0, button_y),
        Vec2::splat(28.0),
    );
    let prev_rect = Rect::from_min_size(
        Pos2::new(play_rect.left() - 6.0 - 28.0, button_y),
        Vec2::splat(28.0),
    );
    let info_rect = Rect::from_min_max(
        Pos2::new(cover.right() + 6.0, rect.top() + 3.0),
        Pos2::new(
            (prev_rect.left() - 6.0).max(cover.right() + 30.0),
            rect.bottom() - 7.0,
        ),
    );
    let info = ui.interact(
        info_rect,
        ui.scope_id().with("music-entry-info"),
        Sense::click(),
    );
    if info.clicked() {
        state.open_overlay();
    }

    let title_size = if compact { 11.0 } else { 12.0 };
    let performer_size = if compact { 10.0 } else { 11.0 };
    let text_x = cover.right() + 6.0;
    truncated_text(
        ui,
        Pos2::new(text_x, rect.top() + top_pad + 1.0),
        &track.title,
        title_size,
        theme::text_primary(),
        (info_rect.right() - text_x).max(1.0),
    );
    truncated_text(
        ui,
        Pos2::new(text_x, rect.top() + top_pad + 16.0),
        &track.performer,
        performer_size,
        theme::text_muted(),
        (info_rect.right() - text_x).max(1.0),
    );

    if icon_button_at(
        ui,
        prev_rect,
        ui.scope_id().with("music-entry-prev"),
        icons::Icon::SkipBack,
        false,
        14.0,
        theme::text_muted(),
    )
    .clicked()
    {
        state.prev();
    }
    if play_button_at(
        ui,
        play_rect,
        ui.scope_id().with("music-entry-play"),
        state.preparing,
        state.playing,
        true,
        14.0,
        theme::text_primary(),
    )
    .clicked()
    {
        state.toggle_play();
    }
    if icon_button_at(
        ui,
        next_rect,
        ui.scope_id().with("music-entry-next"),
        icons::Icon::SkipForward,
        false,
        14.0,
        theme::text_muted(),
    )
    .clicked()
    {
        state.next();
    }
    if icon_button_at(
        ui,
        close_rect,
        ui.scope_id().with("music-entry-close"),
        icons::Icon::Close,
        false,
        14.0,
        theme::text_faint(),
    )
    .clicked()
    {
        state.close();
        events.clear();
        return events;
    }

    // 轨道 / 热区的定位统一由纯几何函数给出：Standalone 满宽贴底，Bare / Merged 保持原位。
    let track_rect = entry_track_rect(rect, style);
    let hit_rect = entry_hit_rect(rect, style);
    let progress_id = ui.scope_id().with("music-entry-progress");
    let progress = ui.interact(hit_rect, progress_id, Sense::click_and_drag());
    let mut preview: Option<f32> = load_scrub_preview(ui, progress_id);
    let mut ratio = preview.unwrap_or_else(|| state.progress());
    if progress.dragged() || progress.clicked() {
        if let Some(pos) = progress.interact_pointer_pos() {
            ratio = ratio_at_x(track_rect, pos.x);
            preview = Some(ratio);
        }
    } else if preview.is_some() && !ui.input(|input| input.pointer.any_down()) {
        state.seek(ratio);
        preview = None;
    }
    store_scrub_preview(ui, progress_id, preview);
    // 缓冲段：本地落盘铺满轨道；TDLib 下载中按真实已下载比例推进
    // 下载进度并入缓冲轨道显示。
    let buffered = state.buffered_fraction();
    // 悬停/拖动缓动：圆点从无到有地放大，轨道同步加粗一档（SmoothSlider 的 hover 反馈）。
    let hover = ui.ctx().animate_bool_with_time(
        progress_id.with("slider-hover"),
        progress.hovered() || progress.dragged(),
        0.12,
    );
    if matches!(style, MusicEntryStyle::Standalone) {
        // 独立卡底部满宽进度条：轨道左右 = 卡片左右，底边贴卡片底边，底部两角按卡片
        // 圆角裁切；不再传 canvas 居中（那会把轨道上下悬空）。
        paint_flush_slider(
            ui,
            track_rect,
            ratio,
            buffered,
            with_alpha(theme::brand(), 0.90),
            STANDALONE_TRACK_H,
            hover,
            3.4 * hover,
            STANDALONE_RADIUS,
        );
    } else {
        paint_slider(
            ui,
            // 画布给 14pt 高：细进度条（2~3pt）上的圆点放大后也不会糊到相邻行。
            Rect::from_center_size(track_rect.center(), Vec2::new(track_rect.width(), 14.0)),
            ratio,
            buffered,
            // dense 进度 bg-blue-500，独立卡 bg-blue-500/90。
            theme::brand(),
            3.0,
            hover,
            3.8 * hover,
        );
    }
    events.extend(state.drain_events());
    events
}

/// 消息区顶部音乐入口的只读数据（宿主形态由宿主给定；消息区固定 [`MusicEntryStyle::Bare`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MusicEntryData {
    pub style: MusicEntryStyle,
}

/// 动作式入口的一帧结果：交给业务层的事件 + 是否还有动画要继续。
#[derive(Debug, Default)]
pub struct MusicEntryOutcome {
    pub events: Vec<MusicPlayerEvent>,
    pub busy: bool,
}

/// 动作式入口：只读 data + 播放器状态，画入口并返回本帧事件。
///
/// 与 [`show_entry`] 的唯一区别是同时回报 `wants_animation`；组件不碰 App / TDLib。
pub fn entry(
    ui: &mut Ui,
    state: &mut MusicPlayerState,
    data: &MusicEntryData,
) -> MusicEntryOutcome {
    let events = show_entry(ui, state, data.style);
    let busy = state.wants_animation();
    MusicEntryOutcome { events, busy }
}
