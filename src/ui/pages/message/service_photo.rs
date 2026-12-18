//! 「更换聊天头像」服务消息卡片。
//!
//! `messageChatChangePhoto` / `messageSuggestProfilePhoto` 画成一张与「设置新壁纸」
//! 同款的方卡——圆形头像预览 + 服务文案 + 「查看头像 / 查看视频」按钮。
//!
//! 按钮文案只用语言包 key：
//! - 静态头像：`ViewPhotoAction`
//! - 动态头像：`ViewVideoAction`

use eframe::egui::{Color32, Rect, Stroke, Ui};

use crate::i18n;
use crate::store::message::{MessageContent, MessageView, ServiceMsg};
use crate::store::service_photo::ServicePhotoView;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::pages::message::{emit_message_event, MessageUiEvent, RowOpts};

use super::service_card::{CardFrame, PREVIEW};

/// 这条服务消息是否走头像卡片。
pub fn is_photo_card(msg: &MessageView) -> bool {
    let MessageContent::Service(service) = &msg.content else {
        return false;
    };
    is_photo_kind(&service.kind) && ServicePhotoView::from_message_content(&service.data).is_some()
}

fn is_photo_kind(kind: &str) -> bool {
    matches!(
        kind,
        "messageChatChangePhoto" | "messageSuggestProfilePhoto"
    )
}

/// 画卡片；命中并成功画完返回 `true`，否则交回 `service::draw` 的普通文案分支。
pub fn draw(ui: &mut Ui, msg: &MessageView, opts: RowOpts) -> bool {
    let MessageContent::Service(service) = &msg.content else {
        return false;
    };
    if !is_photo_kind(&service.kind) {
        return false;
    }
    let Some(view) = ServicePhotoView::from_message_content(&service.data) else {
        return false;
    };

    let card = CardFrame::begin(ui);
    let mut y = card.content_top();

    let preview_side = PREVIEW * card.scale();
    let preview = card.preview(y, preview_side);
    paint_avatar(ui, preview, msg, &view);
    y += preview_side + card.gap();

    let text = card_text(msg, service, opts);
    y = card.paint_text(ui, y, &text);

    let label = i18n::tr_owned(view.action_key());
    let response = card.paint_button(
        ui,
        y,
        &label,
        ui.scope_id().with(("service-photo-card", msg.id)),
    );
    if response.clicked() {
        emit_message_event(
            ui.ctx(),
            MessageUiEvent::ServicePhoto { message_id: msg.id },
        );
    }
    true
}

fn paint_avatar(ui: &Ui, rect: Rect, msg: &MessageView, view: &ServicePhotoView) {
    let title = msg.sender.trim();
    let accent = theme::avatar_color_index(title) as u8;
    let painted = avatars::paint(
        ui,
        rect,
        title,
        accent,
        Some(&view.preview),
        100,
        false,
        Priority::High,
    );
    if !painted {
        // 极端数据：既没有照片像素也没有发送者名，仍保留一个圆形底，避免卡片出现空洞。
        ui.painter().circle_filled(
            rect.center(),
            rect.width() * 0.5,
            theme::blend(theme::notice_surface(), theme::text_primary(), 0.08),
        );
    }
    ui.painter().circle_stroke(
        rect.center(),
        rect.width() * 0.5,
        Stroke::new(1.0, Color32::from_black_alpha(16)),
    );
}

fn card_text(msg: &MessageView, service: &ServiceMsg, opts: RowOpts) -> String {
    match super::service::service_text_plain(msg, service, opts) {
        Ok(text) => text,
        Err(error) => error.message(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(kind: &str, outgoing: bool, animation: Option<serde_json::Value>) -> MessageView {
        MessageView {
            id: 7,
            outgoing,
            sender: "权 王".to_owned(),
            content: MessageContent::Service(ServiceMsg {
                kind: kind.to_owned(),
                text: String::new(),
                data: json!({
                    "@type": kind,
                    "photo": {
                        "@type": "chatPhoto",
                        "id": "9001",
                        "sizes": [{
                            "@type": "photoSize",
                            "type": "s",
                            "width": 320,
                            "height": 320,
                            "photo": { "@type": "file", "id": 9002, "size": 4096 }
                        }],
                        "animation": animation,
                    }
                }),
                member_names: Vec::new(),
                checklist: None,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn change_photo_is_a_card() {
        assert!(is_photo_card(&message(
            "messageChatChangePhoto",
            false,
            None
        )));
        assert!(is_photo_card(&message(
            "messageSuggestProfilePhoto",
            false,
            None
        )));
    }

    #[test]
    fn delete_photo_stays_a_plain_notice() {
        assert!(!is_photo_card(&message(
            "messageChatDeletePhoto",
            false,
            None
        )));
    }

    #[test]
    fn malformed_photo_falls_back_to_the_plain_notice() {
        let mut msg = message("messageChatChangePhoto", false, None);
        if let MessageContent::Service(service) = &mut msg.content {
            service.data = json!({ "@type": "messageChatChangePhoto" });
        }
        assert!(!is_photo_card(&msg));
    }
}
