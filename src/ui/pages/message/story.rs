//! 故事消息（`messageStory`）卡片：转发标题行 + 发布者行 + 9:16 封面 + 时长 / 时间。
//!
//! 数据在 `store::message::StoryMessage`：解析时保留 story_poster_chat_id / story_id /
//! via_mention；App 按 (poster_chat_id, story_id) 拉一次 `getStory` 后回填
//! `state` / `item` / `publisher`。本模块只负责绘制与点击事件，不请求 TDLib。

use eframe::egui::{self, Align2, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::store::message::{MediaContent, MessageView, StoryMessage};
use crate::store::stories::{StoryCardState, StoryKind};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};

/// 卡片基准宽度（随「媒体尺寸比例」缩放，上限 280）。
const CARD_W: f32 = 250.0;
const CARD_PAD_X: f32 = 10.0;
const CARD_PAD_TOP: f32 = 8.0;
const CARD_PAD_BOTTOM: f32 = 10.0;
const HEADER_H: f32 = 16.0;
const AVATAR: f32 = 28.0;
const COVER_RADIUS: u8 = 10;
const ROW_GAP: f32 = 8.0;

/// 气泡内可用宽度下的卡片宽度（`media::natural_width` 与绘制共用同一口径）。
pub(super) fn card_width(max_w: f32, factor: f32) -> f32 {
    (CARD_W * factor).clamp(150.0, 280.0).min(max_w).max(48.0)
}

/// 画一张故事消息卡片；命中 `MediaType::Story` 时由 `media::draw` 转进来。
pub fn draw(ui: &mut Ui, msg: &MessageView, media: &MediaContent) -> bool {
    let Some(story) = media.story.as_ref() else {
        return false;
    };
    let width = ui.available_width().max(120.0);
    let inner_w = (width - CARD_PAD_X * 2.0).max(40.0);
    let cover_h = (inner_w * 16.0 / 9.0).max(1.0);
    let total_h = CARD_PAD_TOP + HEADER_H + ROW_GAP + AVATAR + ROW_GAP + cover_h + CARD_PAD_BOTTOM;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, total_h), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let left = rect.left() + CARD_PAD_X;
    let mut y = rect.top() + CARD_PAD_TOP;

    // ── 顶部转发标题行 ─────────────────────────────────────────
    let header_color = theme::link();
    let icon_rect = Rect::from_min_size(Pos2::new(left, y + 1.0), Vec2::splat(14.0));
    icons::paint(ui, Icon::Forward, icon_rect, header_color);
    let header_text = crate::i18n::tr_owned("own.message.forwarded_story");
    let header_galley =
        ui.painter()
            .layout_no_wrap(header_text, FontId::proportional(12.5), header_color);
    ui.painter().galley(
        Pos2::new(
            left + 14.0 + 6.0,
            y + (HEADER_H - header_galley.size().y) * 0.5,
        ),
        header_galley,
        header_color,
    );
    y += HEADER_H + ROW_GAP;

    // ── 发布者行：复用头像组件 + 名称 Label ──────────────────────
    let avatar_rect = Rect::from_min_size(Pos2::new(left, y), Vec2::splat(AVATAR));
    let publisher = &story.publisher;
    let title = publisher.title.trim();
    let display = if title.is_empty() {
        crate::i18n::tr_owned("own.common.unknown_source")
    } else {
        title.to_owned()
    };
    avatars::paint_account(
        ui,
        avatar_rect,
        &display,
        publisher.accent,
        publisher.photo.as_ref(),
        publisher.deleted,
        100,
        false,
        Priority::Normal,
    );
    let name_rect = Rect::from_min_max(
        Pos2::new(left + AVATAR + 8.0, y),
        Pos2::new(rect.right() - CARD_PAD_X, y + AVATAR),
    );
    let mut name_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("msg-story-publisher", msg.id))
            .max_rect(name_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    name_ui.add(
        egui::Label::new(
            egui::RichText::new(display)
                .font(theme::bold_font(13.0))
                .color(theme::peer_accent_color(Some(publisher.accent))),
        )
        .truncate(),
    );
    y += AVATAR + ROW_GAP;

    // ── 9:16 封面 ─────────────────────────────────────────────
    let cover_rect = Rect::from_min_size(Pos2::new(left, y), Vec2::new(inner_w, cover_h));
    let radii = CornerRadius::same(COVER_RADIUS);
    paint_cover(ui, story, cover_rect, radii);
    // 外壳在 draw_all 之后画状态行：把封面矩形登记成「媒体矩形」，
    // 消息时间就会像普通无文案媒体一样压在封面右下角（圆角与封面一致）。
    ui.ctx()
        .data_mut(|data| data.insert_temp(super::media_rect_id(msg.id), cover_rect));

    if response.clicked() {
        let frame = ui.ctx().cumulative_frame_nr();
        let guard = egui::Id::unique(("msg-story-click", msg.id));
        if ui.ctx().data(|data| data.get_temp::<u64>(guard)) != Some(frame) {
            ui.ctx().data_mut(|data| data.insert_temp(guard, frame));
            eprintln!(
                "[story] 点击消息卡片 message={} poster={} story={} state={:?}",
                msg.id, story.poster_chat_id, story.story_id, story.state
            );
            super::media::emit_open_story(
                ui.ctx(),
                msg.id.max(0) as u64,
                story.poster_chat_id,
                story.story_id,
            );
        }
    }
    true
}

fn paint_cover(ui: &Ui, story: &StoryMessage, rect: Rect, radii: CornerRadius) {
    match story.state {
        StoryCardState::Idle | StoryCardState::Loading => {
            paint_cover_base(ui, rect, radii);
            super::media::paint_media_skeleton(ui, rect, radii);
        }
        StoryCardState::Expired => {
            paint_placeholder(ui, rect, radii, Icon::Clock, "own.message.story_expired");
        }
        StoryCardState::Failed => {
            paint_placeholder(
                ui,
                rect,
                radii,
                Icon::AlertTriangle,
                "own.message.story_unavailable",
            );
        }
        StoryCardState::Ready => {
            let Some(item) = story.item.as_ref() else {
                paint_placeholder(
                    ui,
                    rect,
                    radii,
                    Icon::AlertTriangle,
                    "own.message.story_unavailable",
                );
                return;
            };
            let cover = item.photo.as_ref().or_else(|| item.photo_tiers.last());
            match cover {
                Some(photo) if photo.file_id <= 0 && photo.mini.is_none() => {
                    paint_placeholder(
                        ui,
                        rect,
                        radii,
                        Icon::Image,
                        "own.message.story_unavailable",
                    );
                }
                Some(photo) => {
                    paint_cover_base(ui, rect, radii);
                    let preview = super::media::paint(
                        ui,
                        rect,
                        0,
                        photo.local_path.as_deref(),
                        Some(photo),
                        radii,
                        false,
                        Priority::Normal,
                    );
                    if !preview.painted {
                        if preview.state == super::media::LoadState::Failed {
                            paint_placeholder(
                                ui,
                                rect,
                                radii,
                                Icon::Image,
                                "own.message.story_unavailable",
                            );
                        } else {
                            super::media::paint_media_skeleton(ui, rect, radii);
                        }
                    }
                }
                None => {
                    paint_placeholder(
                        ui,
                        rect,
                        radii,
                        Icon::Image,
                        "own.message.story_unavailable",
                    );
                }
            }
            if item.kind == StoryKind::Video && item.duration > 0.0 {
                super::media::badge(
                    ui,
                    rect.left_top() + egui::vec2(6.0, 6.0),
                    Align2::LEFT_TOP,
                    &story_duration_text(item.duration),
                    false,
                );
            }
        }
    }
}

fn paint_cover_base(ui: &Ui, rect: Rect, radii: CornerRadius) {
    ui.painter().rect_filled(
        rect,
        radii,
        theme::blend(theme::card_bg(), theme::text_muted(), 0.10),
    );
}

fn paint_placeholder(ui: &Ui, rect: Rect, radii: CornerRadius, icon: Icon, text_key: &str) {
    paint_cover_base(ui, rect, radii);
    let center = rect.center();
    let icon_side = 26.0;
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(center - egui::vec2(0.0, 12.0), Vec2::splat(icon_side)),
        theme::text_muted(),
    );
    ui.painter().text(
        center + egui::vec2(0.0, 10.0),
        Align2::CENTER_CENTER,
        crate::i18n::tr_owned(text_key),
        FontId::proportional(12.0),
        theme::text_muted(),
    );
}

/// 视频故事时长角标：按截图样式分钟也补零（00:05）。
fn story_duration_text(seconds: f32) -> String {
    let total = seconds.round().max(0.0) as i32;
    format!("{:02}:{:02}", total / 60, total % 60)
}
