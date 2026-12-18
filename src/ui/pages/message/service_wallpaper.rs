//! 「为此聊天设置了新壁纸」服务消息的卡片。
//!
//! 一条 `messageChatSetBackground` 画成一张 **正方形卡片**——圆形壁纸预览 + 文案 + 操作按钮。
//!
//! # 几何（px 当 pt）
//!
//! - 方卡 208×208，圆角 16，内距 16；
//! - 预览 96 正圆，与文案间隔 8；
//! - 按钮胶囊高约 24、左右内距 16。
//!
//! # 按钮语义
//!
//! 只由 `store::chat_background::WallpaperButton::resolve` 判定（规则 V1），
//! 本模块按返回值取语言包 key（`ViewWallpaperAction` / `RemoveWallpaperAction`）画字，
//! 点击后发 [MessageUiEvent::WallpaperAction] 交给 App。
//!
//! # 哪些消息不出卡片
//!
//! - `old_background_message_id > 0`（设成与对方相同的壁纸）：是**普通提示行**，
//!   走 `service::draw` 的文案分支，不出卡片；
//! - 自己发的 / 群组 / 频道：不出按钮，但**仍然出卡片**（按钮折叠，预览与文案照旧）。

use eframe::egui::{Color32, Rect, Stroke, Ui};

use crate::i18n;
use crate::store::chat_background::{ChatBackgroundView, WallpaperButton, WallpaperCardContext};
use crate::store::message::{MessageContent, MessageView, ServiceMsg};
use crate::theme;
use crate::ui::components::chat_background as paint_bg;
use crate::ui::pages::message::{emit_message_event, MessageUiEvent, RowOpts};

use super::service_card::{CardFrame, PREVIEW};

/// 这条服务消息是不是「设置新壁纸」卡片（`old_background_message_id == 0`）。
///
/// 「同一个壁纸」那条（`old_background_message_id > 0`）走普通文案行，不出卡片。
pub fn is_wallpaper_card(msg: &MessageView) -> bool {
    let MessageContent::Service(service) = &msg.content else {
        return false;
    };
    service.kind == "messageChatSetBackground" && !same_background(service)
}

/// 设成了与对方相同的壁纸：走普通提示行。
fn same_background(service: &ServiceMsg) -> bool {
    service
        .data
        .pointer("/old_background_message_id")
        .and_then(|value| value.as_i64().or_else(|| value.as_str()?.parse().ok()))
        .is_some_and(|id| id > 0)
}

/// 画卡片。命中就画并返回 `true`；不是壁纸卡片返回 `false`（交给 `service::draw`）。
pub fn draw(ui: &mut Ui, msg: &MessageView, opts: RowOpts) -> bool {
    if !is_wallpaper_card(msg) {
        return false;
    }
    let MessageContent::Service(service) = &msg.content else {
        return false;
    };
    let Some(view) = ChatBackgroundView::from_message_content(&service.data) else {
        // 背景字段缺失 / 类型不认识：不画一张空卡，交回普通文案分支（它会报缺字段）。
        return false;
    };
    let button = WallpaperButton::resolve(WallpaperCardContext {
        outgoing: msg.outgoing,
        channel_post: msg.channel_post,
        private_chat: opts.private_chat,
        background_id: view.id,
        current_background_id: opts.chat_background_id,
        peer_allows_background: opts.peer_set_chat_background,
    });

    let card = CardFrame::begin(ui);
    let mut y = card.content_top();

    // ① 圆形预览。
    let preview_side = PREVIEW * card.scale();
    let preview = card.preview(y, preview_side);
    paint_preview(ui, preview, &view);
    y += preview_side + card.gap();

    // ② 文案。
    let text = card_text(msg, service, opts);
    y = card.paint_text(ui, y, &text);

    // ③ 按钮；没有按钮时把内容整体上移半格。
    if let Some(button) = button {
        let label = i18n::tr_owned(button.label_key());
        let response = card.paint_button(
            ui,
            y,
            &label,
            ui.scope_id().with(("wallpaper-card", msg.id)),
        );
        if response.clicked() {
            // 点击交给 App：预览 / 移除的判定与第二层防御都在那里（规则 V1）。
            let chat_id = 0; // App 用 selected_chat 兜底（消息本身不带 chat id）。
            emit_message_event(
                ui.ctx(),
                MessageUiEvent::WallpaperAction {
                    message_id: msg.id,
                    chat_id,
                    button,
                },
            );
        }
    }
    true
}

/// 圆形预览：壁纸缩略图（有文档时）或底色 + 缩略图兜底。
///
/// 圆的几何与裁切全部交给 `components::chat_background::paint_circle`：
/// 卡片与全屏预览必须用同一套绘制，否则「卡片里看到的」和「打开预览后看到的」会漂移。
fn paint_preview(ui: &Ui, rect: Rect, view: &ChatBackgroundView) {
    // 占位底色：深色主题下换一档更暗的灰。
    let placeholder = if theme::is_dark() {
        Color32::from_rgb(0x3f, 0x3f, 0x46)
    } else {
        Color32::from_rgb(0xd4, 0xd4, 0xd8)
    };
    ui.painter()
        .circle_filled(rect.center(), rect.width() * 0.5, placeholder);
    paint_bg::paint_circle(ui, rect, view, theme::is_dark());
    // 圆形外沿压一圈极淡的描边，圆与卡面底色（同为 notice 半透明）才不会糊在一起。
    ui.painter().circle_stroke(
        rect.center(),
        rect.width() * 0.5,
        Stroke::new(1.0, Color32::from_black_alpha(16)),
    );
}

/// 卡片文案：与普通服务消息同一个 `service_text`（语言包 key）。
fn card_text(msg: &MessageView, service: &ServiceMsg, opts: RowOpts) -> String {
    // 复用 `service::draw` 的文案生成器，避免卡片与普通行两套措辞。
    match super::service::service_text_plain(msg, service, opts) {
        Ok(text) => text,
        Err(error) => {
            // 缺 key / 缺字段：卡片里也要能看见原因（不留空白）。真正上报由
            // `service::draw` 那条路径负责，这里只显示。
            error.message()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn service(data: serde_json::Value) -> ServiceMsg {
        ServiceMsg {
            kind: "messageChatSetBackground".to_owned(),
            text: String::new(),
            data,
            member_names: Vec::new(),
            checklist: None,
        }
    }

    fn message(service: ServiceMsg, outgoing: bool) -> MessageView {
        MessageView {
            id: 7,
            outgoing,
            sender: "权 王".to_owned(),
            content: MessageContent::Service(service),
            ..Default::default()
        }
    }

    fn wallpaper_data(old_id: i64) -> serde_json::Value {
        json!({
            "@type": "messageChatSetBackground",
            "old_background_message_id": old_id,
            "only_for_self": false,
            "background": {
                "@type": "chatBackground",
                "background": {
                    "@type": "background",
                    "id": "555",
                    "type": { "@type": "backgroundTypeFill",
                              "fill": { "@type": "backgroundFillSolid", "color": 0x2aabee } }
                },
                "dark_theme_dimming": 0
            }
        })
    }

    #[test]
    fn a_new_wallpaper_is_a_card() {
        assert!(is_wallpaper_card(&message(
            service(wallpaper_data(0)),
            false
        )));
    }

    #[test]
    fn the_same_wallpaper_stays_a_plain_notice_row() {
        // old_background_message_id > 0 是普通提示行，不出卡片。
        assert!(!is_wallpaper_card(&message(
            service(wallpaper_data(9)),
            false
        )));
    }

    #[test]
    fn other_service_messages_are_not_cards() {
        // `ServiceMsg` 实现了 Drop，不能写 `..base`（移动会被禁止）：逐字段构造。
        let mut other = service(wallpaper_data(0));
        other.kind = "messageChatChangeTitle".to_owned();
        assert!(!is_wallpaper_card(&message(other, false)));
    }

    #[test]
    fn a_card_without_a_background_falls_back_to_the_plain_row() {
        // 背景字段缺失：`is_wallpaper_card` 仍为真（卡片分支负责再判一次），
        // 但解析不出背景时必须返回 None，让 `draw` 交回文案分支（那里会报缺字段），
        // 而不是画一张空卡。
        let broken = json!({
            "@type": "messageChatSetBackground",
            "old_background_message_id": 0
        });
        assert!(is_wallpaper_card(&message(service(broken.clone()), false)));
        assert!(ChatBackgroundView::from_message_content(&broken).is_none());
    }
}
