//! 投票媒体的方形缩略图，位于输入框最右侧。
//!
//! 创建投票页的规格：问题行只有文字，简介行与每个选项行的
//! **最右边**是一个正方形媒体块——有媒体时显示缩略图，没有时显示可点击的占位方块。
//!
//! 交互：
//! - 空格子点击 → 打开媒体菜单（选图 / 视频 / 音乐 / 位置 / 链接）；
//! - 图片 / 视频格子点击 → 打开查看器；
//! - 音乐格子点击 → 播放；
//! - 链接 / 位置 / 贴纸点击无动作，悬停显示完整信息；
//! - 任意格子悬停 → 右上角浮出关闭钮，点击清除该媒体。

use eframe::egui::{self, Color32, CornerRadius, Rect, Sense, Ui, Vec2};

use crate::data::icons::Icon;
use crate::data::poll_media::{PollMedia, PollMediaKind};
use crate::theme;
use crate::ui::components::icons;

/// 输入框里方形格子的边长（与 emoji 按钮同高，略大一点更像附件位）。
pub const INLINE_SIDE: f32 = 40.0;
/// 圆角（40pt 方块用 10 更耐看）。
const RADIUS: u8 = 10;
/// 右上角关闭钮直径。
const CLOSE: f32 = 18.0;
/// 关闭钮距格子边缘的内缩。
const CLOSE_INSET: f32 = 2.0;

/// 格子这一帧被要求做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollThumbAction {
    /// 没有动作。
    None,
    /// 空格子被点击：打开媒体菜单选内容。
    OpenMenu,
    /// 有媒体且可预览（图片 / 视频 / 音乐）：打开对应通道。
    Open,
    /// 点了右上角关闭钮：清除该媒体。
    Remove,
}

/// 在给定矩形里画一个媒体格子。
///
/// `media = None` 画「加媒体」占位方块。返回本帧的动作，由调用方决定开会话还是开菜单。
pub fn show_at(
    ui: &mut Ui,
    rect: Rect,
    media: Option<&PollMedia>,
    texture: Option<&egui::TextureHandle>,
    id_salt: &str,
) -> PollThumbAction {
    let radius = CornerRadius::same(RADIUS);
    let response = ui.interact(
        rect,
        ui.scope_id().with(("poll-media-thumb", id_salt)),
        Sense::click(),
    );
    let hovered = response.hovered();
    let Some(media) = media else {
        // 没有媒体时显示曲别针按钮：圆形 hover 底 + 曲别针图标。
        // 选中媒体之后才被方形缩略图取代（附件按钮 → 缩略图）。
        if hovered {
            ui.painter()
                .circle_filled(rect.center(), rect.width() * 0.5, theme::list_hover());
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        icons::paint(
            ui,
            Icon::Paperclip,
            Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
            if hovered {
                theme::text_primary()
            } else {
                theme::text_muted()
            },
        );
        return if response.clicked() {
            PollThumbAction::OpenMenu
        } else {
            PollThumbAction::None
        };
    };

    // 有媒体：铺缩略图（图片 / 视频）或图标底色，再叠一圈描边。
    match texture {
        Some(texture) => {
            let size = texture.resolution_vec2();
            let scale = (rect.width() / size.x).max(rect.height() / size.y);
            let drawn = size * scale;
            let half = Vec2::new(rect.width() / drawn.x, rect.height() / drawn.y) * 0.5;
            let uv = Rect::from_center_size(egui::pos2(0.5, 0.5), half * 2.0);
            ui.painter()
                .add(egui::Shape::image(texture.id(), rect, uv, Color32::WHITE));
        }
        None => {
            ui.painter()
                .rect_filled(rect, radius, theme::composer_surface());
            icons::paint(
                ui,
                media.icon(),
                Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
                theme::text_muted(),
            );
        }
    }
    ui.painter().rect_stroke(
        rect,
        radius,
        egui::Stroke::new(1.0, theme::divider()),
        egui::StrokeKind::Inside,
    );
    if hovered {
        ui.painter().rect_filled(
            rect,
            radius,
            Color32::from_black_alpha(if texture.is_some() { 44 } else { 14 }),
        );
    }

    // 右上角关闭钮：悬停才出现，点击优先级高于打开预览。
    let mut action = PollThumbAction::None;
    if hovered {
        let close = Rect::from_center_size(
            egui::pos2(
                rect.right() - CLOSE_INSET - CLOSE * 0.5,
                rect.top() + CLOSE_INSET + CLOSE * 0.5,
            ),
            Vec2::splat(CLOSE),
        );
        let close_resp = ui.interact(
            close,
            ui.scope_id().with(("poll-media-thumb-close", id_salt)),
            Sense::click(),
        );
        ui.painter().circle_filled(
            close.center(),
            CLOSE * 0.5,
            if close_resp.hovered() {
                theme::blend(Color32::from_black_alpha(190), Color32::WHITE, 0.18)
            } else {
                Color32::from_black_alpha(165)
            },
        );
        icons::paint(ui, Icon::Close, close.shrink(4.0), Color32::WHITE);
        if close_resp.clicked() {
            action = PollThumbAction::Remove;
        }
    }

    if action == PollThumbAction::None && response.clicked() {
        action = match media.kind() {
            PollMediaKind::Photo | PollMediaKind::Video | PollMediaKind::Audio => {
                PollThumbAction::Open
            }
            // 链接 / 位置 / 贴纸没有可打开的通道（V2：不做假交互）。
            PollMediaKind::Sticker | PollMediaKind::Location | PollMediaKind::Link => {
                PollThumbAction::None
            }
        };
    }
    if hovered
        && matches!(
            media.kind(),
            PollMediaKind::Photo | PollMediaKind::Video | PollMediaKind::Audio
        )
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // 只能看不能点的类型：悬停给出完整信息（长链接尤其需要）。
    if let Some(info) = info_text(media) {
        if info != media.label() {
            response.clone().on_hover_text(info);
        }
    }
    action
}

/// 格子下方的文件名（输入框里放不下时用悬停气泡代替，这里只在独立区块里用）。
pub fn label(media: &PollMedia) -> String {
    media.label()
}

/// 链接 / 坐标这类「只能看不能点」的媒体的信息文本。
pub fn info_text(media: &PollMedia) -> Option<String> {
    match media {
        PollMedia::Link { url } => Some(url.clone()),
        PollMedia::Location {
            latitude,
            longitude,
            title,
            address,
        } => {
            let mut text = format!("{latitude:.5}, {longitude:.5}");
            if !title.trim().is_empty() {
                text = format!("{title}\n{text}");
            }
            if !address.trim().is_empty() {
                text.push_str(&format!("\n{address}"));
            }
            Some(text)
        }
        PollMedia::Sticker { name, .. } => Some(name.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_info_shows_full_url() {
        let media = PollMedia::Link {
            url: "https://example.com/a/very/long/path".into(),
        };
        assert_eq!(
            info_text(&media).as_deref(),
            Some("https://example.com/a/very/long/path")
        );
    }

    #[test]
    fn location_info_shows_coordinates_and_title() {
        let media = PollMedia::Location {
            latitude: 39.9042,
            longitude: 116.4074,
            title: "北京".into(),
            address: String::new(),
        };
        let text = info_text(&media).unwrap();
        assert!(text.starts_with("北京"));
        assert!(text.contains("39.90420"));
    }

    #[test]
    fn photo_and_audio_are_previewable_but_link_is_not() {
        let photo = PollMedia::Photo {
            path: std::path::PathBuf::from("a.jpg"),
            width: 10,
            height: 10,
        };
        assert!(info_text(&photo).is_none(), "图片不弹信息气泡");
        let link = PollMedia::Link {
            url: "https://t.me".into(),
        };
        assert!(info_text(&link).is_some(), "链接必须能看全文");
    }
}
