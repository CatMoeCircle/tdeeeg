//! 媒体面板：表情 / 贴纸 / GIF 三 tab 的公共部分（tab 栏、格子基元、空态）。
//!
//! 只有 Composer host 会走到这里；格子的渲染交给宿主提供的 MediaTileRenderer。
//! 贴纸 pane 在 `media_sticker.rs`，GIF pane 在 `media_gif.rs`。

use std::time::Duration;

use eframe::egui::{self, Align2, FontId, Id, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::theme;

use crate::ui::components::icons::{self, Icon};

use super::media_contract::{
    self, GifContract, MediaAction, MediaPane, MediaTileRenderer, MediaTileVisual, StickerContract,
};
use super::metrics::{MEDIA_TABS_HEIGHT, MOBILE_TABS_HEIGHT};
use super::model::{Action, PickerState};

/// 会员贴纸角标：直径 14pt，距格子右 / 下各 3pt（PremiumStickerBadge 的黑底白星
/// 只是位置按本面板放到右下角）。
const PREMIUM_BADGE_SIDE: f32 = 14.0;
const PREMIUM_BADGE_INSET: f32 = 3.0;
/// 圆内星标边长：14 的圆里留 2.5pt 边距。
const PREMIUM_BADGE_GLYPH: f32 = 9.0;

/// Composer 表情面板的三个 tab：表情 / 贴纸 / GIF（顺序固定，表情在最前）。
pub(super) fn media_pane_tabs() -> [Option<MediaPane>; 3] {
    // StickerPanel 的 tab 顺序：Emoji -> GIF -> 贴纸。
    [None, Some(MediaPane::Gif), Some(MediaPane::Sticker)]
}

pub(super) fn pane_tab_content(pane: Option<MediaPane>) -> (Icon, String) {
    match pane {
        None => (Icon::Smile, crate::i18n::tr("lng_switch_emoji", "Emoji")),
        Some(MediaPane::Gif) => (Icon::Film, crate::i18n::tr("lng_switch_gifs", "GIF 动态图")),
        Some(MediaPane::Sticker) => (Icon::Smile, crate::i18n::tr("lng_switch_stickers", "LiveStoryHighlightFeatureEmoji")),
    }
}

pub(super) fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out = text.chars().take(max.saturating_sub(1)).collect::<String>();
    out.push('…');
    out
}

/// 底部 tab 栏：顶部分隔线、三格均分、选中项是圆角 8 的
/// 品牌淡底 + 品牌字色，图标 20pt + 10pt 文案上下排。
pub(super) fn draw_media_tabs(
    ui: &mut Ui,
    state: &mut PickerState,
    active: Option<MediaPane>,
) -> Vec<Action> {
    let tabs = media_pane_tabs();
    let width = state.effective_width();
    let (bar, _) = ui.allocate_exact_size(Vec2::new(width, MEDIA_TABS_HEIGHT), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(bar.left(), bar.top()),
            Pos2::new(bar.right(), bar.top()),
        ],
        Stroke::new(1.0, theme::divider()),
    );
    let cell_width = width / tabs.len() as f32;
    for (index, pane) in tabs.into_iter().enumerate() {
        // 药丸：左右各留 8，高 40（py-1 + 图标 20 + gap 2 + 文案 10 + py-1）。
        let tab = Rect::from_center_size(
            Pos2::new(
                bar.left() + index as f32 * cell_width + cell_width / 2.0,
                bar.top() + 1.0 + (MEDIA_TABS_HEIGHT - 1.0) / 2.0,
            ),
            Vec2::new((cell_width - 16.0).max(0.0), 40.0),
        );
        let response = ui.interact(
            tab,
            Id::unique(("emoji-media-tab", state.host, index)),
            Sense::click(),
        );
        let selected = active == pane;
        if selected || response.hovered() {
            ui.painter().rect_filled(
                tab,
                egui::CornerRadius::same(8),
                if selected {
                    theme::brand_softer()
                } else {
                    theme::hover_bg()
                },
            );
        }
        let color = if selected {
            theme::brand()
        } else {
            theme::text_muted()
        };
        let (icon, label) = pane_tab_content(pane);
        icons::paint(
            ui,
            icon,
            Rect::from_center_size(
                Pos2::new(tab.center().x, tab.top() + 4.0 + 10.0),
                Vec2::splat(20.0),
            ),
            color,
        );
        ui.painter().text(
            Pos2::new(tab.center().x, tab.bottom() - 4.0 - 5.0),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(10.0),
            color,
        );
        if response.clicked() && !selected {
            state.media_query.clear();
            state.media_query_changed_at = None;
            state.media_actions.push(MediaAction::ShowPane(pane));
        }
    }
    Vec::new()
}

/// 移动端底部悬浮分段条：居中的「表情符号 / GIF / 贴纸」药丸 + 右侧圆形关闭钮。
/// 选中段是浅色圆角胶囊 + 主文字色，未选中为弱化文字；关闭钮独立成圆。
pub(super) fn draw_mobile_tabs(
    ui: &mut Ui,
    state: &mut PickerState,
    active: Option<MediaPane>,
    safe_bottom: f32,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let width = ui.available_width().max(0.0);
    let (area, _) = ui.allocate_exact_size(
        Vec2::new(width, MOBILE_TABS_HEIGHT + safe_bottom),
        Sense::hover(),
    );
    let row = Rect::from_min_size(area.min, Vec2::new(width, MOBILE_TABS_HEIGHT));
    let close_side = 42.0;
    let close_gap = 16.0;
    let pill_w = (width * 0.56).clamp(180.0, 248.0);
    let pill_h = 44.0;
    let pill = Rect::from_center_size(row.center(), Vec2::new(pill_w, pill_h));
    crate::ui::components::widgets::glass_shadow(ui, pill, pill_h * 0.5);
    ui.painter()
        .rect_filled(pill, pill_h * 0.5, theme::glass_surface());
    ui.painter().rect_stroke(
        pill,
        pill_h * 0.5,
        Stroke::new(1.0, theme::list_selected_border()),
        egui::StrokeKind::Inside,
    );
    let tabs = media_pane_tabs();
    let seg_w = ((pill.width() - 8.0) / tabs.len() as f32).max(0.0);
    for (index, pane) in tabs.into_iter().enumerate() {
        let seg = Rect::from_center_size(
            Pos2::new(
                pill.left() + 4.0 + seg_w * (index as f32 + 0.5),
                pill.center().y,
            ),
            Vec2::new((seg_w - 2.0).max(0.0), pill_h - 8.0),
        );
        let response = ui.interact(
            seg,
            Id::unique(("emoji-mobile-tab", state.host, index)),
            Sense::click(),
        );
        let selected = active == pane;
        if selected {
            ui.painter()
                .rect_filled(seg, (pill_h - 8.0) * 0.5, theme::hover_bg());
        }
        // 触屏上 pointer 会停在最后点击处：未选中段不再画 hover 底色，否则看起来像同时选了
        // 两段（桌面鼠标悬停只提亮文字即可）。
        let color = if selected || response.hovered() {
            theme::text_primary()
        } else {
            theme::text_muted()
        };
        ui.painter().text(
            seg.center(),
            Align2::CENTER_CENTER,
            mobile_pane_label(pane),
            FontId::proportional(14.0),
            color,
        );
        if response.clicked() && !selected {
            state.query.clear();
            state.media_query.clear();
            state.media_query_changed_at = None;
            state.media_actions.push(MediaAction::ShowPane(pane));
        }
    }
    let close = Rect::from_center_size(
        Pos2::new(
            row.right() - close_gap - close_side * 0.5,
            row.center().y,
        ),
        Vec2::splat(close_side),
    );
    let response = ui.interact(
        close,
        Id::unique(("emoji-mobile-close", state.host)),
        Sense::click(),
    );
    crate::ui::components::widgets::glass_shadow(ui, close, close_side * 0.5);
    ui.painter().rect_filled(
        close,
        close_side * 0.5,
        if response.hovered() {
            theme::glass_surface_active()
        } else {
            theme::glass_surface()
        },
    );
    ui.painter().rect_stroke(
        close,
        close_side * 0.5,
        Stroke::new(1.0, theme::list_selected_border()),
        egui::StrokeKind::Inside,
    );
    icons::paint(
        ui,
        Icon::Close,
        Rect::from_center_size(close.center(), Vec2::splat(20.0)),
        theme::text_muted(),
    );
    if response.clicked() {
        actions.push(Action::Close);
    }
    actions
}

fn mobile_pane_label(pane: Option<MediaPane>) -> String {
    match pane {
        None => crate::i18n::tr("Emoji", "Emoji"),
        Some(MediaPane::Gif) => "GIF".to_string(),
        Some(MediaPane::Sticker) => crate::i18n::tr("AttachSticker", "AttachSticker"),
    }
}

/// 贴纸 / GIF 格子的点击目标类型（决定 fallback 字符与 renderer 回调）。
#[derive(Clone, Copy)]
pub(super) enum MediaTileKind<'a> {
    Sticker(&'a StickerContract),
    Gif(&'a GifContract),
}

/// 未就绪媒体使用统一的闪烁正方形骨架。
pub(super) fn paint_skeleton(ui: &Ui, rect: Rect) {
    crate::ui::components::sticker::paint_placeholder(ui, rect.shrink(2.0), None);
}

fn paint_media_placeholder(ui: &Ui, rect: Rect, _visual: MediaTileVisual) {
    paint_skeleton(ui, rect);
}

/// 画一个贴纸 / GIF 格；返回是否被点击。
pub(super) fn draw_media_tile(
    ui: &mut Ui,
    renderer: Option<&dyn MediaTileRenderer>,
    rect: Rect,
    id: Id,
    kind: MediaTileKind<'_>,
    frozen: bool,
) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(
            rect.shrink(2.0),
            egui::CornerRadius::same(8),
            theme::hover_bg(),
        );
    }
    let visual = match kind {
        MediaTileKind::Sticker(sticker) => media_contract::sticker_visual(sticker),
        MediaTileKind::Gif(gif) => media_contract::gif_visual(gif),
    };
    // 贴纸不必铺满整格：内容缩成居中的正方形，一排 5 个时也不显得拥挤。
    let inner = match kind {
        MediaTileKind::Sticker(_) => {
            let side = (rect.width().min(rect.height()) - 16.0).max(8.0);
            Rect::from_center_size(rect.center(), Vec2::splat(side))
        }
        MediaTileKind::Gif(_) => rect.shrink(5.0),
    };
    let mut painted = false;
    if matches!(visual, MediaTileVisual::Render | MediaTileVisual::Thumbnail) {
        if let Some(renderer) = renderer {
            // 滚动途中走 frozen：已加载的继续用缓存纹理，没加载过的返回 false 画骨架。
            painted = if frozen {
                match kind {
                    MediaTileKind::Sticker(sticker) => {
                        renderer.paint_sticker_cached(ui, sticker, inner)
                    }
                    MediaTileKind::Gif(gif) => renderer.paint_gif_cached(ui, gif, inner),
                }
            } else {
                match kind {
                    MediaTileKind::Sticker(sticker) => renderer.paint_sticker(ui, sticker, inner),
                    MediaTileKind::Gif(gif) => renderer.paint_gif(ui, gif, inner),
                }
            };
        }
    }
    if !painted {
        match kind {
            MediaTileKind::Sticker(sticker) => {
                // 滚动途中 renderer 为 None：只画通用骨架，不登记轮廓请求，
                // 否则「只是路过」的格子也会向 TDLib 要 outline / 光栅化 SVG。
                let outline = (renderer.is_some() && !frozen).then_some(sticker.file_id);
                crate::ui::components::sticker::paint_placeholder(ui, inner, outline);
            }
            MediaTileKind::Gif(_) => paint_media_placeholder(ui, rect, visual),
        }
    }
    // 会员角标只属于贴纸格：GIF 没有这个特性，懒加载骨架格没有贴纸对象也进不来这里。
    if let MediaTileKind::Sticker(sticker) = kind {
        if sticker.premium {
            paint_premium_badge(ui, rect);
        }
    }
    response.clicked()
}

/// 会员贴纸角标：黑色半透明圆底 + 白色小星，压在贴纸图右下角。
///
/// 只做视觉提示，不注册 interact（点它等于点格子，会员拦截走格子的点击判定）。
fn paint_premium_badge(ui: &Ui, tile: Rect) {
    let badge = Rect::from_min_size(
        Pos2::new(
            tile.right() - PREMIUM_BADGE_INSET - PREMIUM_BADGE_SIDE,
            tile.bottom() - PREMIUM_BADGE_INSET - PREMIUM_BADGE_SIDE,
        ),
        Vec2::splat(PREMIUM_BADGE_SIDE),
    );
    // 深色 / 浅色主题都用半透明黑底 + 白星：压在贴纸图上都能看清。
    ui.painter().circle_filled(
        badge.center(),
        PREMIUM_BADGE_SIDE / 2.0,
        egui::Color32::from_black_alpha(115),
    );
    icons::paint(
        ui,
        Icon::Star,
        Rect::from_center_size(badge.center(), Vec2::splat(PREMIUM_BADGE_GLYPH)),
        theme::contrast_text(egui::Color32::BLACK),
    );
}

pub(super) fn draw_media_empty(ui: &mut Ui, width: f32, loading: bool, text: &str) {
    let height = ui.available_height().max(60.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    if loading {
        crate::ui::components::widgets::spinner_at(
            ui,
            Rect::from_center_size(rect.center(), Vec2::splat(24.0)),
        );
        ui.ctx().request_repaint_after(Duration::from_millis(80));
    } else {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(13.0),
            theme::text_faint(),
        );
    }
}
