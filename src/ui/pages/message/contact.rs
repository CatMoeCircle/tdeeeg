//! 名片（messageContact）。
//!
//! 280pt 圆角卡片 = `theme::card_bg()` 底 + 10% 对端 accent 表面 +
//! 左侧 3pt 斜纹彩条 + 右上对端自定义 emoji 回复底纹 +
//! 44pt 头像 + 名字（对端 accent 可读主色，16pt）/ 电话（同色，14pt）；
//! 已知用户（user_id > 0）底部再加一条分隔线与「发消息 / 添加联系人」两个对端强调色操作
//! （悬停时略降透明度，纯视觉，点击不做事）。未知用户（user_id <= 0）按
//! 只显示头像与名字、没有操作行。
//!
//! 布局注意：出站消息的气泡内容区是 right_to_left 布局，所以卡片内部用
//! allocate_ui_with_layout(固定宽度, 显式 LTR) 明确方向与宽度，避免被父布局撑满气泡。
//!
//! 契约见 ui/message/mod.rs 模块文档：命中本部件负责的类型时绘制并返回 true。

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Layout, Pos2, Rect, Sense, Ui,
    Vec2,
};

use crate::store::message::{ContactMsg, MessageContent, MessageView};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::{avatars, emoji, peer_accent};

/// 卡片期望宽度 280；可用宽度更小时收缩。
const CARD_W: f32 = 280.0;
/// 卡片圆角 12。
const CARD_RADIUS: f32 = 12.0;
/// 卡片左内边距 16。
const PAD_L: f32 = 16.0;
/// 卡片右内边距 12。
const PAD_R: f32 = 12.0;
/// 卡片上下内边距 12。
const PAD_V: f32 = 12.0;
/// 头像直径（48 扣掉卡片内边距后按 44pt 收口）。
const AVATAR: f32 = 44.0;
/// 头像与文字列的间距 12。
const GAP: f32 = 12.0;
/// 操作行高度 40。
const ACTION_H: f32 = 40.0;
/// 操作行分隔线的左右缩进 16。
const ACTION_INSET: f32 = 16.0;
/// 名字字号 16。
const NAME_SIZE: f32 = 16.0;
/// 电话字号 14。
const PHONE_SIZE: f32 = 14.0;
/// 操作按钮字号。
const ACTION_SIZE: f32 = 14.0;
/// 右下角回复底纹盒子宽度（与 `emoji::paint_reply_pattern` 的 122×56 图案盒一致）。
const PATTERN_W: f32 = 122.0;
/// 右下角回复底纹盒子高度。
const PATTERN_H: f32 = 56.0;

pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    let MessageContent::Contact(item) = &msg.content else {
        return false;
    };
    let name = display_name(item);
    let phone = phone_text(item);
    let known = item.user_id > 0;
    let accent = accent_index(item, msg);
    // 气泡内可用宽度可能小于 280（窄窗口 / 小面板），先按可用宽度收口再建子 Ui。
    let width = ui.available_width().min(CARD_W);
    ui.allocate_ui_with_layout(Vec2::new(width, 0.0), Layout::top_down(Align::Min), |ui| {
        // 关闭默认 item_spacing，卡片内间距全部用固定 pt。
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.set_width(width);
        card(
            ui,
            msg,
            &name,
            &phone,
            known,
            accent,
            width,
            item.photo.as_ref(),
            item.deleted,
            item.background_emoji,
        );
    });
    true
}

/// 画整张名片卡（背景 + 彩条 + 头像 + 文字 + 操作行）。
fn card(
    ui: &mut Ui,
    msg: &MessageView,
    name: &str,
    phone: &str,
    known: bool,
    accent: u8,
    width: f32,
    photo: Option<&crate::store::models::AvatarPhoto>,
    deleted: bool,
    background_emoji: Option<i64>,
) {
    let show_phone = known && !phone.is_empty();
    let header_h = PAD_V * 2.0 + AVATAR;
    let actions_h = if known { 1.0 + ACTION_H } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, header_h + actions_h), Sense::hover());
    if rect.width() < 40.0 || rect.height() < 20.0 {
        return;
    }

    // 卡片底：气泡卡片底色 + 10% 对端 accent 表面；圆角与卡片一致。
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(CARD_RADIUS as u8),
        theme::card_bg(),
    );
    let radius = CornerRadius::same(CARD_RADIUS as u8);
    peer_accent::paint_surface(ui, rect, radius, Some(accent));
    let accent_color = theme::peer_accent_color(Some(accent));
    // 对端自定义 emoji 回复底纹铺在卡片右上角（底色之上、内容之下），
    // 与 Unigram ContactContent 的 MessageReplyPattern 对齐。
    let pattern_w = PATTERN_W.min(rect.width());
    let pattern_h = PATTERN_H.min(rect.height());
    let pattern_rect = Rect::from_min_size(
        Pos2::new(rect.right() - pattern_w, rect.top()),
        Vec2::new(pattern_w, pattern_h),
    );
    let _ = emoji::paint_reply_pattern(ui, background_emoji, pattern_rect, accent_color);
    // 左侧 3pt 斜纹彩条。
    peer_accent::paint_striped_bar_rounded(ui, rect, radius, Some(accent));

    // 头像：圆角跟「设置 → 外观 → 聊天列表 → 头像圆角角度」保持一致。
    let avatar_rect = Rect::from_min_size(
        Pos2::new(rect.left() + PAD_L, rect.top() + PAD_V),
        Vec2::splat(AVATAR),
    );
    avatars::paint_account(
        ui,
        avatar_rect,
        name,
        accent,
        photo,
        deleted,
        super::avatar_radius(ui),
        false,
        Priority::Low,
    );

    // 名字在左、电话在下面，整块在头像高度里垂直居中。
    let text_left = avatar_rect.right() + GAP;
    let text_w = (rect.right() - PAD_R - text_left).max(16.0);
    let name_galley = ellipsized(ui, name, FontId::proportional(NAME_SIZE), text_w);
    let phone_galley =
        show_phone.then(|| ellipsized(ui, phone, FontId::proportional(PHONE_SIZE), text_w));
    let name_h = name_galley.size().y;
    let phone_h = phone_galley
        .as_ref()
        .map(|galley| galley.size().y + 1.0)
        .unwrap_or(0.0);
    let mut y = rect.top() + PAD_V + ((AVATAR - (name_h + phone_h)) * 0.5).max(0.0);
    let painter = ui.painter();
    // egui 没有字重：0.3pt 偏移重绘一次模拟半粗。
    painter.galley(
        Pos2::new(text_left + 0.3, y),
        name_galley.clone(),
        accent_color,
    );
    painter.galley(Pos2::new(text_left, y), name_galley, accent_color);
    y += name_h;
    if let Some(galley) = phone_galley {
        painter.galley(Pos2::new(text_left, y + 1.0), galley, accent_color);
    }

    if !known {
        return;
    }

    // 操作行：accent 25% 分隔线 + 两个等宽操作。
    let action_top = rect.top() + header_h;
    let [ar, ag, ab, _] = accent_color.to_srgba_unmultiplied();
    let divider = Rect::from_min_size(
        Pos2::new(rect.left() + ACTION_INSET, action_top),
        Vec2::new((width - ACTION_INSET * 2.0).max(1.0), 1.0),
    );
    ui.painter().rect_filled(
        divider,
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(ar, ag, ab, 64),
    );

    let mid = rect.center().x;
    let button_top = action_top + 1.0;
    let buttons = [
        (
            Rect::from_min_max(
                Pos2::new(rect.left(), button_top),
                Pos2::new(mid, button_top + ACTION_H),
            ),
            crate::i18n::tr("SendMessage", "发送消息"),
        ),
        (
            Rect::from_min_max(
                Pos2::new(mid, button_top),
                Pos2::new(rect.right(), button_top + ACTION_H),
            ),
            crate::i18n::tr("AddContactTitle", "添加联系人"),
        ),
    ];
    for (index, (button, label)) in buttons.into_iter().enumerate() {
        let response = ui.interact(
            button,
            egui::Id::unique(("msg-contact-action", msg.id, index)),
            Sense::click(),
        );
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        // 悬停时整段文字淡到 80%，点击不做任何事。
        let color = if response.hovered() {
            accent_color.gamma_multiply(0.8)
        } else {
            accent_color
        };
        ui.painter().text(
            button.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(ACTION_SIZE),
            color,
        );
    }
}

/// 名字单行截断：超宽时逐字回退并补省略号（egui 没有内置 truncate 的 painter 版本）。
fn ellipsized(ui: &Ui, text: &str, font: FontId, max_w: f32) -> std::sync::Arc<egui::Galley> {
    let color = Color32::PLACEHOLDER;
    let full = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), color);
    if full.size().x <= max_w {
        return full;
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate: String = chars.iter().collect::<String>() + "…";
        let galley = ui.painter().layout_no_wrap(candidate, font.clone(), color);
        if galley.size().x <= max_w {
            return galley;
        }
    }
    full
}

/// 名片展示名：优先用消息里携带的姓名。
fn display_name(item: &ContactMsg) -> String {
    let name = item.name.trim();
    if name.is_empty() {
        crate::i18n::tr("Contacts", "联系人")
    } else {
        name.to_owned()
    }
}

/// 电话号码：TDLib 给的不带前导 +，这里补齐（一处理）。
fn phone_text(item: &ContactMsg) -> String {
    let phone = item.phone.trim();
    if phone.is_empty() {
        return String::new();
    }
    format!("+{}", phone.trim_start_matches('+'))
}

/// 联系人色号：用户自己的颜色设置优先；缓存里没有时按 abs(user_id) % 7 稳定取内置色，
/// 未知用户退回发送者色号。
fn accent_index(item: &ContactMsg, msg: &MessageView) -> u8 {
    if item.user_id > 0 {
        item.accent.unwrap_or_else(|| {
            item.user_id
                .rem_euclid(theme::AVATAR_GRADIENTS.len() as i64) as u8
        })
    } else {
        msg.accent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 名片走对端 accent：名字 / 电话都用可读主色；带 background_emoji 时绘制不 panic。
    #[test]
    fn contact_card_uses_peer_accent_and_pattern_without_panic() {
        let ctx = egui::Context::default();
        let _ = crate::theme::setup(&ctx);
        let mut msg = MessageView {
            id: 9401,
            ..MessageView::default()
        };
        msg.content = MessageContent::Contact(ContactMsg {
            name: "Alice".to_string(),
            phone: "15551234567".to_string(),
            user_id: 7001,
            accent: Some(3),
            background_emoji: Some(900_008),
            ..ContactMsg::default()
        });
        let expected = theme::peer_accent_color(Some(3));
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        ));
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(400.0);
            assert!(draw(ui, &msg), "名片应命中 Contact 内容并绘制");
        });
        output.textures_delta.clear();
        let accent_texts = output
            .shapes
            .iter()
            .filter(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => {
                    let label = &text.galley.job.text;
                    (label.contains("Alice") || label.contains("+15551234567"))
                        && (text.fallback_color == expected
                            || text
                                .galley
                                .job
                                .sections
                                .iter()
                                .any(|section| section.format.color == expected))
                }
                _ => false,
            })
            .count();
        assert!(
            accent_texts >= 2,
            "名字与电话都应以对端 accent 主色绘制，实际匹配 {accent_texts} 段"
        );
    }
}
