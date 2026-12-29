//! 故事消息（`messageStory`）卡片：转发标题行 + 发布者行 + 9:16 封面 + 时长 / 时间。
//!
//! 数据在 `store::message::StoryMessage`：解析时保留 story_poster_chat_id / story_id /
//! via_mention；App 按 (poster_chat_id, story_id) 拉一次 `getStory` 后回填
//! `state` / `item` / `publisher`。本模块只负责绘制与点击事件，不请求 TDLib。

use eframe::egui::{self, Align2, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::store::message::{MediaContent, MessageView, StoryMessage};
use crate::store::stories::{
    StoryAreaKind, StoryAreaPosition, StoryCardState, StoryItem, StoryKind, StoryOrigin,
};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};

use super::{BUBBLE_MEDIA_INSET_X, BUBBLE_RADIUS, BUBBLE_TEXT_PAD_X};

/// 卡片基准宽度（随「媒体尺寸比例」缩放，上限 280）。
const CARD_W: f32 = 250.0;
/// 文字行相对气泡内缘的水平内缩：与媒体气泡里的转发 / 回复头部同口径（气泡外缘 8pt）。
const TEXT_PAD: f32 = BUBBLE_TEXT_PAD_X - BUBBLE_MEDIA_INSET_X;
/// 顶部留白：气泡外框已留 2pt，这里再补 4pt，与普通转发头的 6pt 顶部一致。
const TOP_PAD: f32 = 4.0;
const HEADER_H: f32 = 15.0;
/// 发布者头像：与转发消息头部的小头像同尺寸（16pt），名称紧随其后。
const AVATAR: f32 = 16.0;
const AVATAR_GAP: f32 = 4.0;
const HEADER_GAP: f32 = 4.0;
const COVER_GAP: f32 = 6.0;
/// 来源胶囊贴故事左下角：与画面边缘 8pt 内缩，底部默认让出 20pt 安全区。
const SOURCE_INSET_X: f32 = 8.0;
const SOURCE_HEIGHT: f32 = 22.0;
/// 封面圆角与气泡外圆角同心：气泡半径减掉内缘留白。
const COVER_RADIUS: u8 = BUBBLE_RADIUS - BUBBLE_MEDIA_INSET_X as u8;

/// 气泡内可用宽度下的卡片宽度（`media::natural_width` 与绘制共用同一口径）。
pub(super) fn card_width(max_w: f32, factor: f32) -> f32 {
    (CARD_W * factor).clamp(150.0, 280.0).min(max_w).max(48.0)
}

/// 来源胶囊的可点击几何：与绘制使用同一组坐标，避免热区和视觉错位。
fn source_pill_rect(media_rect: Rect, bottom_inset: f32) -> Rect {
    let available_w = (media_rect.width() - SOURCE_INSET_X * 2.0).max(0.0);
    let max_w = if available_w > 0.0 {
        available_w
    } else {
        media_rect.width().max(0.0)
    };
    let height = SOURCE_HEIGHT.min(media_rect.height());
    let bottom = (media_rect.bottom() - bottom_inset).max(media_rect.top() + height);
    Rect::from_min_size(
        Pos2::new(
            media_rect.left() + SOURCE_INSET_X.min(media_rect.width() * 0.5),
            bottom - height,
        ),
        Vec2::new(max_w, height),
    )
}

/// 故事区域（`story.areas`）的点击目标：只取区域自带的 chat_id / message_id 或 url，
/// 不使用转帖来源（`repost_info.origin`）里的会话 / 故事 id。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StoryAreaTargetKind {
    Message { chat_id: i64, message_id: i64 },
    Link { url: String },
}

/// 一个有效可点击区域：命中矩形 + 目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoryAreaHit {
    pub rect: Rect,
    pub target: StoryAreaTargetKind,
}

/// 区域中心点 + 宽高百分比 → 媒体矩形内的命中矩形。
fn story_area_rect(media_rect: Rect, position: &StoryAreaPosition) -> Option<Rect> {
    if position.width <= 0.0 || position.height <= 0.0 {
        return None;
    }
    let center = Pos2::new(
        media_rect.left() + position.x / 100.0 * media_rect.width(),
        media_rect.top() + position.y / 100.0 * media_rect.height(),
    );
    let size = Vec2::new(
        (position.width / 100.0 * media_rect.width()).max(60.0),
        (position.height / 100.0 * media_rect.height()).max(30.0),
    );
    Some(clamp_rect(Rect::from_center_size(center, size), media_rect))
}

/// 区域类型 → 可跳转目标；缺少目标会话 / 消息或外链为空时不算有效区域。
fn area_jump_target(area: &crate::store::stories::StoryArea) -> Option<StoryAreaTargetKind> {
    match &area.kind {
        StoryAreaKind::Message {
            chat_id,
            message_id,
        } if *chat_id != 0 && *message_id > 0 => Some(StoryAreaTargetKind::Message {
            chat_id: *chat_id,
            message_id: *message_id,
        }),
        StoryAreaKind::Link { url } => {
            let url = url.trim();
            if url.is_empty() {
                None
            } else {
                Some(StoryAreaTargetKind::Link {
                    url: url.to_owned(),
                })
            }
        }
        _ => None,
    }
}

/// 故事媒体上真正可点击的区域（消息 / 外链）；消息型区域按 Unigram 的来源胶囊
/// 固定到左下角，外链仍按区域坐标绘制。
pub(crate) fn story_area_hits(
    media_rect: Rect,
    item: &StoryItem,
    source_bottom_inset: f32,
) -> Vec<StoryAreaHit> {
    let mut hits = Vec::new();
    let origin_visible = matches!(
        &item.origin,
        Some(StoryOrigin::PublicStory { chat_id, .. }) if *chat_id != 0
    );
    if !origin_visible {
        if let Some(area) = item.areas.iter().rev().find(
            |area| matches!(&area.kind, StoryAreaKind::Message { chat_id, .. } if *chat_id != 0),
        ) {
            if let Some(target) = area_jump_target(area) {
                hits.push(StoryAreaHit {
                    rect: source_pill_rect(media_rect, source_bottom_inset),
                    target,
                });
            }
        }
    }
    for area in &item.areas {
        if !matches!(&area.kind, StoryAreaKind::Link { .. }) {
            continue;
        }
        let Some(target) = area_jump_target(area) else {
            continue;
        };
        let Some(rect) = story_area_rect(media_rect, &area.position) else {
            continue;
        };
        hits.push(StoryAreaHit { rect, target });
    }
    hits
}

/// 在故事媒体矩形里绘制来源胶囊 / 外链区域贴纸。
///
/// 消息型区域按 Unigram 的来源胶囊处理：固定到左下角，不再按 `story.areas`
/// 的坐标浮在画面中间；返回实际绘制出来的热区，供查看器点击命中。
pub(crate) fn paint_story_areas(
    ui: &Ui,
    media_rect: Rect,
    item: &StoryItem,
    source_bottom_inset: f32,
) -> Vec<StoryAreaHit> {
    let mut hits = Vec::new();
    // 转帖来源优先于消息区域；两者都只画左下角这一颗来源胶囊。
    if let Some(StoryOrigin::PublicStory { chat_id, .. }) = &item.origin {
        if *chat_id != 0 {
            let title = item.origin_target.title.trim();
            let label = if title.is_empty() {
                crate::i18n::tr_owned("StoryViewMessage")
            } else {
                title.to_owned()
            };
            let icon = if item.origin_target.is_channel {
                Icon::Megaphone
            } else {
                Icon::Users
            };
            let slot = source_pill_rect(media_rect, source_bottom_inset);
            let _ = paint_capsule_in_slot(ui, slot, icon, &label, true);
        }
    }
    let origin_visible = matches!(
        &item.origin,
        Some(StoryOrigin::PublicStory { chat_id, .. }) if *chat_id != 0
    );
    if !origin_visible {
        for area in item.areas.iter().rev() {
            if !matches!(&area.kind, StoryAreaKind::Message { chat_id, .. } if *chat_id != 0) {
                continue;
            }
            let Some(target) = area_jump_target(area) else {
                continue;
            };
            let title = area.target.title.trim();
            let label = if title.is_empty() {
                crate::i18n::tr_owned("StoryViewMessage")
            } else {
                title.to_owned()
            };
            let icon = if area.target.is_channel {
                Icon::Megaphone
            } else {
                Icon::Users
            };
            let slot = source_pill_rect(media_rect, source_bottom_inset);
            let rect = paint_capsule_in_slot(ui, slot, icon, &label, true);
            hits.push(StoryAreaHit { rect, target });
            break;
        }
    }
    for area in &item.areas {
        if !matches!(&area.kind, StoryAreaKind::Link { .. }) {
            continue;
        }
        let Some(target) = area_jump_target(area) else {
            continue;
        };
        let label = match &area.kind {
            StoryAreaKind::Link { url } => link_label(url),
            _ => continue,
        };
        let Some(area_rect) = story_area_rect(media_rect, &area.position) else {
            continue;
        };
        let anchor = Pos2::new(area_rect.left() + 4.0, area_rect.top() + 4.0);
        let max_w = (area_rect.width() - 8.0).max(60.0);
        let rect = paint_capsule(ui, anchor, max_w, Icon::Link2, &label);
        hits.push(StoryAreaHit { rect, target });
    }
    hits
}

/// 链接贴纸的短标签：取主机名，取不到就用原文。
fn link_label(url: &str) -> String {
    let trimmed = url.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let host = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without_scheme);
    if host.is_empty() {
        trimmed.to_owned()
    } else {
        host.to_owned()
    }
}

fn clamp_rect(rect: Rect, bounds: Rect) -> Rect {
    let w = rect.width().min(bounds.width());
    let h = rect.height().min(bounds.height());
    let x = rect
        .left()
        .clamp(bounds.left(), (bounds.right() - w).max(bounds.left()));
    let y = rect
        .top()
        .clamp(bounds.top(), (bounds.bottom() - h).max(bounds.top()));
    Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::stories::{StoryArea, StoryAreaPosition, StoryAreaTarget, StoryOrigin};

    fn message_area(x: f32, y: f32, w: f32, h: f32, chat_id: i64, message_id: i64) -> StoryArea {
        StoryArea {
            position: StoryAreaPosition {
                x,
                y,
                width: w,
                height: h,
                rotation: 0.0,
                corner_radius: 0.0,
            },
            kind: StoryAreaKind::Message {
                chat_id,
                message_id,
            },
            target: StoryAreaTarget::default(),
        }
    }

    #[test]
    fn area_hit_only_inside_area_rect() {
        let media = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 700.0));
        let mut item = StoryItem::default();
        item.areas
            .push(message_area(50.0, 30.0, 40.0, 20.0, -100, 42));
        // 消息型区域固定到左下角来源胶囊，目标是区域自带的 chat_id / message_id。
        let hits = story_area_hits(media, &item, 20.0);
        assert_eq!(
            hits.first().map(|hit| &hit.target),
            Some(&StoryAreaTargetKind::Message {
                chat_id: -100,
                message_id: 42
            })
        );
        assert_eq!(
            hits.first().map(|hit| hit.rect),
            Some(Rect::from_min_size(
                Pos2::new(8.0, 658.0),
                Vec2::new(384.0, 22.0)
            ))
        );
        // 原区域坐标不再占着封面中间的热区。
        assert!(hits
            .iter()
            .all(|hit| !hit.rect.contains(Pos2::new(200.0, 210.0))));
    }

    #[test]
    fn origin_without_area_is_not_clickable() {
        let media = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 700.0));
        let mut item = StoryItem::default();
        item.origin = Some(StoryOrigin::PublicStory {
            chat_id: -200,
            story_id: 7,
        });
        item.areas.push(message_area(50.0, 30.0, 40.0, 20.0, 0, 0));
        assert!(story_area_hits(media, &item, 20.0).is_empty());
    }

    #[test]
    fn message_area_without_message_id_is_ignored() {
        let media = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 700.0));
        let mut item = StoryItem::default();
        item.areas
            .push(message_area(50.0, 30.0, 40.0, 20.0, -100, 0));
        assert!(story_area_hits(media, &item, 20.0).is_empty());
    }
}

/// 深色半透明胶囊：图标 + 单行省略文字。
fn paint_capsule(ui: &Ui, anchor: Pos2, max_w: f32, icon: Icon, label: &str) -> Rect {
    let height = 26.0;
    let slot = Rect::from_min_size(anchor, Vec2::new(max_w.max(60.0), height));
    paint_capsule_in_slot(ui, slot, icon, label, false)
}

fn paint_capsule_in_slot(ui: &Ui, slot: Rect, icon: Icon, label: &str, compact: bool) -> Rect {
    let (pad_x, icon_side, gap, font_size) = if compact {
        (7.0, 12.0, 4.0, 11.5)
    } else {
        (9.0, 13.0, 5.0, 12.0)
    };
    let measure = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(font_size),
        egui::Color32::WHITE,
    );
    let desired = pad_x * 2.0 + icon_side + gap + measure.size().x;
    let min_width = if compact { 48.0 } else { 60.0 };
    let width = desired
        .max(min_width)
        .min(slot.width())
        .max(1.0_f32.min(slot.width()));
    let rect = Rect::from_min_size(
        Pos2::new(slot.left(), slot.center().y - slot.height() * 0.5),
        Vec2::new(width, slot.height()),
    );
    ui.painter().rect_filled(
        rect,
        rect.height() * 0.5,
        egui::Color32::from_black_alpha(112),
    );
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(
            Pos2::new(rect.left() + pad_x + icon_side * 0.5, rect.center().y),
            Vec2::splat(icon_side),
        ),
        egui::Color32::WHITE,
    );
    let text_w = (rect.width() - pad_x * 2.0 - icon_side - gap).max(8.0);
    let mut job = egui::text::LayoutJob::single_section(
        label.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(font_size),
            color: egui::Color32::WHITE,
            ..Default::default()
        },
    );
    job.wrap.max_width = text_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(
            rect.left() + pad_x + icon_side + gap,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        egui::Color32::WHITE,
    );
    rect
}

/// 画一张故事消息卡片；命中 `MediaType::Story` 时由 `media::draw` 转进来。
pub fn draw(ui: &mut Ui, msg: &MessageView, media: &MediaContent) -> bool {
    let Some(story) = media.story.as_ref() else {
        return false;
    };
    let width = ui.available_width().max(120.0);
    let cover_h = (width * 16.0 / 9.0).max(1.0);
    // 封面直接贴到气泡内缘：气泡外框自身只有 2pt 留白，与普通图片 / 视频气泡的
    // 白边厚度一致；卡片不再整体再缩一圈，否则会出现过粗的白色外边框。
    let total_h = TOP_PAD + HEADER_H + HEADER_GAP + AVATAR + COVER_GAP + cover_h;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, total_h), Sense::hover());
    let left = rect.left() + TEXT_PAD;
    let right = rect.right() - TEXT_PAD;
    let mut y = rect.top() + TOP_PAD;

    // ── 顶部转发标题行 ─────────────────────────────────────────
    let header_color = theme::link();
    let icon_rect = Rect::from_min_size(
        Pos2::new(left, y + (HEADER_H - 12.0) * 0.5),
        Vec2::splat(12.0),
    );
    icons::paint(ui, Icon::Forward, icon_rect, header_color);
    let header_text = crate::i18n::tr_owned("own.message.forwarded_story");
    let header_galley =
        ui.painter()
            .layout_no_wrap(header_text, FontId::proportional(12.5), header_color);
    ui.painter().galley(
        Pos2::new(
            left + 12.0 + AVATAR_GAP,
            y + (HEADER_H - header_galley.size().y) * 0.5,
        ),
        header_galley,
        header_color,
    );
    y += HEADER_H + HEADER_GAP;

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
        Pos2::new(left + AVATAR + AVATAR_GAP, y),
        Pos2::new(right, y + AVATAR),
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
                .font(theme::bold_font(12.0))
                .color(theme::peer_accent_color(Some(publisher.accent))),
        )
        .truncate(),
    );
    y += AVATAR + COVER_GAP;

    // ── 9:16 封面 ─────────────────────────────────────────────
    let cover_rect = Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(width, cover_h));
    let radii = CornerRadius::same(COVER_RADIUS);
    paint_cover(ui, story, cover_rect, radii);
    // 外壳在 draw_all 之后画状态行：把封面矩形登记成「媒体矩形」，
    // 消息时间就会像普通无文案媒体一样压在封面右下角（圆角与封面一致）。
    ui.ctx()
        .data_mut(|data| data.insert_temp(super::media_rect_id(msg.id), cover_rect));

    // 消息卡片两个独立点击区：顶部「转发自」标题行 + 发布者行一起跳转发布者主页；
    // 下方 9:16 封面才打开故事查看器（点击职责对调，见改动记录）。
    let header_rect = Rect::from_min_max(
        rect.left_top(),
        Pos2::new(
            rect.right(),
            rect.top() + TOP_PAD + HEADER_H + HEADER_GAP + AVATAR + 4.0,
        ),
    );
    let header_response = ui
        .interact(
            header_rect,
            egui::Id::unique(("msg-story-open-chat", msg.id)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if header_response.clicked() {
        super::emit_message_event(
            ui.ctx(),
            super::MessageUiEvent::OpenChat(story.poster_chat_id),
        );
    }

    let cover_response = ui
        .interact(
            cover_rect,
            egui::Id::unique(("msg-story-open", msg.id)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if cover_response.clicked() {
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
