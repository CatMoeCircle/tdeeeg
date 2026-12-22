//! 模态通用小件：翻译、标签、输入框、提示文字、联系人/会话行与搜索过滤。

use eframe::egui::{self, Color32, FontId, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::data::icons::Icon;
use crate::store::models::{ChatItem, ContactItem};

use crate::theme;
use crate::ui::components::icons;
use crate::ui::components::widgets;

pub(super) fn tr(text: &str) -> String {
    crate::i18n::tr_owned(text)
}

pub(super) fn label(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
    widgets::text(ui, rect.min, text, 12.0, theme::text_muted());
}

pub(super) fn text_field(
    ui: &mut Ui,
    id: &str,
    value: &mut String,
    placeholder: &str,
    multiline: bool,
    limit: usize,
    width: f32,
) -> bool {
    let width = if width > 0.0 {
        width
    } else {
        ui.available_width()
    };
    let mut changed = false;
    egui::Frame::new()
        .fill(theme::composer_surface())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            // 内层宽度要扣掉 Frame 的左右内边距（10+10），否则整行比可用宽度多 20pt，
            // 会把模态卡片的 min_rect 撑宽（右侧莫名多出一条空白，和底栏对不齐）。
            // 再留 2pt 给描边/自带内边距，避免外层 Frame 比可用宽度宽一点点。
            ui.set_width((width - 22.0).max(60.0));
            let mut edit = if multiline {
                egui::TextEdit::multiline(value)
            } else {
                egui::TextEdit::singleline(value)
            }
            .id_salt(id)
            .hint_text(tr(placeholder))
            .font(FontId::proportional(14.0))
            .text_color(theme::text_primary())
            .desired_width((width - 42.0).max(60.0));
            if multiline {
                edit = edit.desired_rows(3);
            }
            if ui.add(edit).changed() {
                if value.chars().count() > limit {
                    *value = value.chars().take(limit).collect();
                }
                changed = true;
            }
        });
    changed
}

pub(super) fn note(ui: &mut Ui, text: &str, color: Color32) {
    ui.label(egui::RichText::new(tr(text)).size(12.0).color(color));
}

pub(super) fn contact_matches(contact: &ContactItem, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || contact.name.to_lowercase().contains(&query)
        || contact
            .username
            .as_deref()
            .unwrap_or("")
            .to_lowercase()
            .contains(&query)
}

pub(super) fn chat_matches(chat: &ChatItem, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty() || chat.title.to_lowercase().contains(&query)
}

pub(super) fn visible_contacts<'a>(
    contacts: &'a [ContactItem],
    query: &str,
) -> Vec<&'a ContactItem> {
    contacts
        .iter()
        .filter(|contact| contact_matches(contact, query))
        .take(80)
        .collect()
}

pub(super) fn visible_chats<'a>(
    chats: &'a [&'a ChatItem],
    query: &str,
    exclude: Option<i64>,
) -> Vec<&'a ChatItem> {
    chats
        .iter()
        .copied()
        .filter(|chat| Some(chat.id) != exclude && chat_matches(chat, query))
        .take(80)
        .collect()
}

pub(super) fn contact_row(ui: &mut Ui, contact: &ContactItem, selected: Option<bool>) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 54.0), Sense::click());
    let selected = selected.unwrap_or(false);
    if selected {
        ui.painter().rect_filled(rect, 10.0, theme::brand_soft());
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 10.0, theme::list_hover());
    }
    let avatar = Rect::from_min_size(rect.min + Vec2::new(8.0, 9.0), Vec2::splat(36.0));
    if contact.deleted {
        // 已注销 / 空账户联系人：分享目标列表里的头像同样画幽灵图标。
        crate::ui::components::avatars::paint_deleted(ui, avatar, 100);
    } else {
        crate::ui::components::avatars::paint(
            ui,
            avatar,
            &contact.name,
            contact.accent,
            contact.photo.as_ref(),
            100,
            contact.online,
            crate::tdlib::queue::Priority::Low,
        );
    }
    let text_right = rect.right() - if selected { 34.0 } else { 10.0 };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                pos2(avatar.right() + 10.0, rect.top() + 8.0),
                pos2(text_right, rect.bottom() - 8.0),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.spacing_mut().item_spacing.y = 2.0;
    child.add(
        egui::Label::new(
            egui::RichText::new(tr(&contact.name))
                .size(14.0)
                .color(theme::text_primary()),
        )
        .truncate(),
    );
    let subtitle = contact.username.as_deref().unwrap_or(&contact.status);
    child.add(
        egui::Label::new(
            egui::RichText::new(tr(subtitle))
                .size(12.0)
                .color(theme::text_muted()),
        )
        .truncate(),
    );
    if selected {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                pos2(rect.right() - 18.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::brand(),
        );
    }
    response.clicked()
}

pub(super) fn pos2(x: f32, y: f32) -> Pos2 {
    Pos2::new(x, y)
}

/// 转发目标行的点击结果：主体 / 右侧二级箭头 / 未点中。
pub(super) enum ChatRowHit {
    None,
    Row,
    More,
}

/// 分享/转发弹窗的会话行：
/// 36pt 头像（真实照片，缺省渐变首字母）+ 标题 / 副标题 + 右侧多选圆勾。
///
/// avatar_radius 由调用方按对话列表同一口径算好（chat_list::avatar_radius_for）：
/// 话题群方形、用户圆形，弹窗里的形状与列表里必须一致。
pub(super) fn chat_row(
    ui: &mut Ui,
    chat: &ChatItem,
    selected: bool,
    subtitle: Option<&str>,
    has_more: bool,
    avatar_radius: u8,
) -> ChatRowHit {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 48.0), Sense::click());
    let row = rect.shrink2(Vec2::new(4.0, 1.0));
    if selected {
        ui.painter().rect_filled(row, 10.0, theme::brand_soft());
    } else if response.hovered() {
        ui.painter().rect_filled(row, 10.0, theme::list_hover());
    }
    let avatar = Rect::from_min_size(rect.min + Vec2::new(12.0, 6.0), Vec2::splat(36.0));
    // 与对话列表同一套头像管线：有照片走 avatars 缓存/下载，没有才铺渐变首字母。
    crate::ui::pages::chat_list::paint_avatar(ui, avatar, chat, avatar_radius);
    if chat.shows_online_dot() {
        let center = Pos2::new(avatar.right() - 3.0, avatar.bottom() - 3.0);
        ui.painter().circle_filled(center, 6.0, theme::card_bg());
        ui.painter().circle_filled(center, 4.0, theme::ONLINE_GREEN);
    }

    let check = Pos2::new(rect.right() - 22.0, rect.center().y);
    let more_rect = has_more.then(|| {
        Rect::from_center_size(
            Pos2::new(check.x - 24.0, rect.center().y),
            Vec2::splat(20.0),
        )
    });
    let more_response = more_rect.map(|more_rect| {
        let more_response = ui.interact(
            more_rect,
            ui.make_persistent_id(("forward-topic-more", chat.id)),
            Sense::click(),
        );
        // 论坛 / 频道私信目标还有下一层话题选择，用 chevron 明确提示。
        icons::paint(
            ui,
            Icon::ChevronRight,
            more_rect.shrink(3.0),
            if more_response.hovered() {
                theme::text_primary()
            } else {
                theme::text_faint()
            },
        );
        more_response
    });
    if selected {
        ui.painter().circle_filled(check, 10.0, theme::brand());
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(check, Vec2::splat(14.0)),
            theme::on_brand(),
        );
    } else {
        ui.painter()
            .circle_stroke(check, 9.5, Stroke::new(1.5, theme::divider()));
    }

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                pos2(avatar.right() + 12.0, rect.top() + 4.0),
                pos2(
                    check.x - if has_more { 38.0 } else { 22.0 },
                    rect.bottom() - 4.0,
                ),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.add_space(if subtitle.is_some() { 4.0 } else { 13.0 });
    child.add(
        egui::Label::new(
            egui::RichText::new(tr(&chat.title))
                .size(14.0)
                .color(theme::text_primary()),
        )
        .truncate(),
    );
    if let Some(subtitle) = subtitle {
        child.add_space(1.0);
        child.add(
            egui::Label::new(
                egui::RichText::new(subtitle)
                    .size(12.0)
                    .color(theme::text_muted()),
            )
            .truncate(),
        );
    }
    if more_response.is_some_and(|response| response.clicked()) {
        ChatRowHit::More
    } else if response.clicked() {
        ChatRowHit::Row
    } else {
        ChatRowHit::None
    }
}
