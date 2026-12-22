//! 话题行（论坛话题 / 频道私信话题）共用绘制。
//!
//! 使用方：
//! - ui::pages::topics_panel：对话列表里展开的话题面板（list 布局 / 直通消息群组）；
//! - ui::pages::message::topic_bar：对话页左侧话题栏、顶部 / 底部话题胶囊、右侧话题侧边栏。
//!
//! 话题头像（论坛话题 = 方形话题图标 emoji / 色块 + 首字母，私信话题 = 圆形用户头像）+
//! 标题/时间 + 发送人/预览 + 未读角标；颜色一律走 theme，不写死深浅色。

use eframe::egui::{
    self, Align, Color32, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder, Vec2,
};

use crate::store::topics::TopicItem;
use crate::theme;
use crate::ui::components::icons::{self, Icon};

/// 一行话题的高度（行高 68 + 下间距 2）。
pub const ROW_H: f32 = 68.0;
/// 方形话题头像边长。
pub const AVATAR: f32 = 44.0;
/// 论坛话题头像圆角百分比（方形话题图标，约 rounded-xl）。
const FORUM_AVATAR_RADIUS: u8 = 25;
/// 私信话题（= 用户）头像圆角百分比：用户头像一律圆形。
const USER_AVATAR_RADIUS: u8 = 100;
/// 左侧图标栏单元高度（图标 36 + 标题一行）。
pub const RAIL_CELL_H: f32 = 68.0;
/// 行内左右内边距。
const PAD_X: f32 = 10.0;
const PAD_Y: f32 = 10.0;
/// 话题标签栏（左侧图标栏）宽度。
pub const TAG_PANEL_WIDTH: f32 = 72.0;

/// Telegram 话题图标 6 档色板（TDLib forumTopicIcon.color；未知值按默认蓝）。
pub const TOPIC_COLORS: [u32; 6] = [
    0x6F_B9_F0, 0xFF_D6_7E, 0xCB_86_DB, 0x8E_EE_98, 0xFF_93_B2, 0xFB_6F_5F,
];

/// 话题图标色 -> egui 颜色（不在色板内时退回默认蓝）。
pub fn icon_color(color: i32) -> Color32 {
    let value = color as u32;
    let value = if TOPIC_COLORS.contains(&value) {
        value
    } else {
        TOPIC_COLORS[0]
    };
    Color32::from_rgb(
        ((value >> 16) & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        (value & 0xFF) as u8,
    )
}

/// 话题名首字母（论坛话题头像里的占位字形）。
pub fn initial(item: &TopicItem) -> String {
    crate::store::topics::topic_initial(&item.title)
}

/// 话题头像该用哪一档圆角：私信话题画的是对方本人（用户头像 → 圆形），
/// 论坛话题是话题图标（方形 → 25%）。
pub fn avatar_radius_pct(item: &TopicItem) -> u8 {
    if item.id.is_direct_messages() {
        USER_AVATAR_RADIUS
    } else {
        FORUM_AVATAR_RADIUS
    }
}

/// 方形话题头像。论坛话题画图标（emoji）或「色块 + 首字母」；私信话题画对方头像。
pub fn avatar(ui: &Ui, rect: Rect, item: &TopicItem) {
    avatar_tinted(ui, rect, item, None);
}

/// 话题头像里的内容形态：图标 emoji / 自定义 emoji / 纯文本占位。
///
/// 只有纯文本（首字母 / General 的「#」）才铺话题色块，图标直接画在透明背景上。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AvatarContent<'a> {
    /// 演示 / 兜底用的系统 emoji。
    Emoji(&'a str),
    /// TDLib `forumTopicIcon.custom_emoji_id`（贴纸文件，纹理就绪后绘制）。
    CustomEmoji(i64),
    /// 没有图标：首字母（General 是「#」）。
    Text,
}

/// 按优先级判定话题头像该画什么：系统 emoji → 自定义 emoji → 纯文本。
fn avatar_content(item: &TopicItem) -> AvatarContent<'_> {
    if item.custom_emoji_id != 0 {
        return AvatarContent::CustomEmoji(item.custom_emoji_id);
    }
    if let Some(emoji) = item.icon_emoji.as_deref().filter(|emoji| !emoji.is_empty()) {
        return AvatarContent::Emoji(emoji);
    }
    AvatarContent::Text
}

/// 同上，但允许覆盖纯文本占位的底色（选中态染强调色， 把图标路径染成 accent）。
///
/// 色块（话题底色 / 选中强调色）只服务于「纯文本」占位。话题带图标时——自定义 emoji
/// （TDLib `forumTopicIcon.custom_emoji_id`）或演示用系统 emoji——图标本身就是话题标识，
/// 直接画在透明背景上，不再铺色块；只有首字母与 General 的「#」才画底色。
pub fn avatar_tinted(ui: &Ui, rect: Rect, item: &TopicItem, tint: Option<Color32>) {
    if item.id.is_direct_messages() {
        if item.deleted {
            // 频道私信对方已注销 / 空账户：话题行头像同样画幽灵图标。
            crate::ui::components::avatars::paint_deleted(ui, rect, avatar_radius_pct(item));
        } else {
            crate::ui::components::avatars::paint(
                ui,
                rect,
                &item.title,
                item.accent,
                item.photo.as_ref(),
                // 私信话题画的是对方本人：用户头像一律圆形，只有论坛话题才是方角。
                avatar_radius_pct(item),
                false,
                crate::tdlib::queue::Priority::Normal,
            );
        }
        return;
    }
    match avatar_content(item) {
        // 演示 / 兜底图标：系统 emoji 贴图（Apple CBDT）直接画在透明背景中央。
        AvatarContent::Emoji(emoji) => {
            paint_topic_emoji(ui, rect, emoji);
            return;
        }
        // 自定义 emoji 图标：缓存就绪就直接画（同样不铺底色）；没就绪时继续用
        // Unicode emoji / 纯文本占位。
        //
        // 话题列表可能同时出现十几张 WEBM 自定义 emoji；这里只画 TDLib 静态缩略图，
        // 不能走 paint_cached 给每张图常驻一个视频解码器（会超过解码槽上限并抖动）。
        AvatarContent::CustomEmoji(id) => {
            if crate::ui::components::emoji::paint_cached_thumbnail(
                ui,
                id,
                rect.shrink(rect.width() * 0.1),
            ) {
                return;
            }
            if let Some(emoji) = item.icon_emoji.as_deref().filter(|emoji| !emoji.is_empty()) {
                paint_topic_emoji(ui, rect, emoji);
                return;
            }
        }
        AvatarContent::Text => {}
    }
    let radius = (rect.width() * avatar_radius_pct(item) as f32 / 100.0).round() as u8;
    if item.is_general {
        // General 话题：灰底「#」；选中时底色染成强调色（选中态）。
        let fill = tint.unwrap_or_else(theme::divider);
        let fg = if tint.is_some() {
            Color32::WHITE
        } else {
            theme::text_primary()
        };
        ui.painter().rect_filled(rect, radius, fill);
        paint_centered_text(ui, rect, "#", rect.width() * 0.5, fg);
        return;
    }
    // 纯文本占位（首字母）：话题色块 + 白色首字母。
    ui.painter().rect_filled(
        rect,
        radius,
        tint.unwrap_or_else(|| icon_color(item.icon_color)),
    );
    paint_centered_text(
        ui,
        rect,
        &initial(item),
        rect.width() * 0.46,
        Color32::WHITE,
    );
}

/// 系统 emoji 话题图标：只画 emoji，不铺色块，背景保持透明。
fn paint_topic_emoji(ui: &Ui, rect: Rect, emoji: &str) {
    // 没有色块后图标可以放大到接近整个头像位（有色块时只有 0.52）。
    let galley = ui.painter().layout_no_wrap(
        emoji.to_owned(),
        egui::FontId::proportional(rect.width() * 0.78),
        Color32::WHITE,
    );
    let pos = egui::pos2(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(pos, galley.clone(), Color32::WHITE);
    crate::ui::components::emoji::overlay_galley(ui, &galley, pos);
}

/// 居中画一行文字（话题头像里的首字母 / General 的「#」）。
fn paint_centered_text(ui: &Ui, rect: Rect, text: &str, size: f32, color: Color32) {
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), egui::FontId::proportional(size), color);
    ui.painter().galley(
        egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
}

/// 时间文案（当天 HH:MM，其余按日期），与聊天列表一致。
fn time_text(ts: i64) -> String {
    if ts <= 0 {
        String::new()
    } else {
        crate::ui::pages::message::chat_time_text(ts)
    }
}

/// 未读角标（圆形胶囊，蓝底白字；静音会话画灰色）。
fn unread_badge(ui: &Ui, right_x: f32, center_y: f32, unread: i32, muted: bool) {
    if unread <= 0 {
        return;
    }
    let label = if unread > 99 {
        "99+".to_owned()
    } else {
        unread.to_string()
    };
    let galley = ui.painter().layout_no_wrap(
        label.clone(),
        egui::FontId::proportional(10.0),
        Color32::WHITE,
    );
    let width = (galley.size().x + 10.0).max(18.0);
    let rect = Rect::from_min_size(
        egui::pos2(right_x - width, center_y - 9.0),
        Vec2::new(width, 18.0),
    );
    ui.painter().rect_filled(
        rect,
        9.0,
        if muted {
            theme::BADGE_GRAY
        } else {
            theme::badge()
        },
    );
    ui.painter().galley(
        egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        Color32::WHITE,
    );
}

/// 行背景：选中（当前打开的话题）/ 悬停。
fn paint_row_background(ui: &Ui, rect: Rect, active: bool, hovered: bool) {
    if active {
        crate::ui::components::widgets::hover_shadow(ui, rect, 12.0);
        ui.painter().rect_filled(rect, 12.0, theme::list_selected());
        ui.painter().rect_stroke(
            rect,
            12.0,
            Stroke::new(1.0, theme::list_selected_border()),
            egui::StrokeKind::Inside,
        );
    } else if hovered {
        ui.painter().rect_filled(rect, 12.0, theme::list_hover());
    }
}

/// 一条完整话题行（列表 / 侧边栏共用）。
pub fn row(ui: &mut Ui, item: &TopicItem, active: bool) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::click());
    let body = Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.bottom() - 2.0));
    paint_row_background(ui, body, active, response.hovered());

    let avatar_rect = Rect::from_min_size(
        egui::pos2(body.left() + PAD_X, body.top() + PAD_Y),
        Vec2::splat(AVATAR),
    );
    avatar(ui, avatar_rect, item);

    let content_left = avatar_rect.right() + 10.0;
    let content_right = body.right() - PAD_X;
    let pinned = item.pinned;
    let time = time_text(item.preview.as_ref().map(|p| p.date).unwrap_or(0));
    let time_galley = ui.painter().layout_no_wrap(
        time.clone(),
        egui::FontId::proportional(12.0),
        theme::text_faint(),
    );
    let time_w = time_galley.size().x;
    let right_x = content_right - time_w;
    let line_top = body.top() + PAD_Y;
    let line_center = line_top + 10.0;
    // 时间始终在右上角；置顶画一枚小图钉在时间下方，不把时间塞进灰色胶囊。
    if !time.is_empty() {
        ui.painter().galley(
            egui::pos2(right_x, line_center - time_galley.size().y * 0.5),
            time_galley,
            theme::text_faint(),
        );
    }
    if pinned {
        let pin = Rect::from_center_size(
            egui::pos2(content_right - 7.0, line_top + 25.0),
            Vec2::splat(13.0),
        );
        icons::paint_rotated(
            ui,
            Icon::Pin,
            pin,
            theme::text_faint(),
            std::f32::consts::FRAC_PI_4,
        );
    }

    // 标题行 + 预览行：用子 Ui 的两行 Label（truncate 处理超长话题名）。
    let text_rect = Rect::from_min_max(
        egui::pos2(content_left, line_top),
        egui::pos2(right_x - 4.0, body.bottom() - 6.0),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(text_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(ui.clip_rect().intersect(body));
    let title = if item.closed {
        format!(
            "{} [{}]",
            item.title,
            crate::i18n::tr("TopicClosed", "BusinessHoursProfileNowClosed")
        )
    } else {
        item.title.clone()
    };
    child.add(
        egui::Label::new(RichText::new(title).size(14.0).color(theme::text_primary())).truncate(),
    );
    if item.preview.is_some() {
        child.add_space(2.0);
        // 发送者名单独上色（话题列表里是主题蓝），正文保持灰色；两段各截断。
        child.horizontal(|row| {
            row.spacing_mut().item_spacing.x = 0.0;
            let Some(preview) = &item.preview else {
                return;
            };
            let prefix = if preview.outgoing {
                format!("{}: ", crate::i18n::tr("You", "own.common.you"))
            } else if !preview.sender_name.trim().is_empty() {
                format!("{}: ", preview.sender_name)
            } else {
                String::new()
            };
            if !prefix.is_empty() {
                let color = if preview.outgoing {
                    theme::text_faint()
                } else {
                    theme::brand()
                };
                row.add(egui::Label::new(RichText::new(prefix).size(12.0).color(color)).truncate());
            }
            row.add(
                egui::Label::new(
                    RichText::new(preview.text.clone())
                        .size(12.0)
                        .color(theme::text_muted()),
                )
                .truncate(),
            );
        });
    }

    // 未读角标固定画在预览行右侧（头像上不叠角标）。
    if item.unread > 0 {
        unread_badge(ui, content_right, line_top + 27.0, item.unread, item.muted);
    }

    response
}

/// 左侧图标栏单元：72pt 宽
/// 上方 36pt 图标、下方 12pt 居中标题，未读数在右上角；选中只把图标/标题染成强调色。
pub fn rail_item(ui: &mut Ui, item: &TopicItem, active: bool, width: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, RAIL_CELL_H), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect.shrink2(Vec2::new(4.0, 2.0)), 8.0, theme::list_hover());
    }
    let icon_rect = Rect::from_min_size(
        egui::pos2(rect.center().x - 18.0, rect.top() + 4.0),
        Vec2::splat(36.0),
    );
    avatar_tinted(ui, icon_rect, item, active.then_some(theme::brand()));
    if item.unread > 0 {
        let dot = Rect::from_min_size(
            egui::pos2(rect.right() - 20.0, rect.top() + 4.0),
            Vec2::splat(16.0),
        );
        ui.painter().rect_filled(
            dot,
            8.0,
            if item.muted {
                theme::BADGE_GRAY
            } else {
                theme::badge()
            },
        );
        let galley = ui.painter().layout_no_wrap(
            if item.unread > 9 {
                "9+".to_owned()
            } else {
                item.unread.to_string()
            },
            egui::FontId::proportional(9.0),
            Color32::WHITE,
        );
        ui.painter().galley(
            egui::pos2(
                dot.center().x - galley.size().x * 0.5,
                dot.center().y - galley.size().y * 0.5,
            ),
            galley,
            Color32::WHITE,
        );
    }
    let name_rect = Rect::from_min_max(
        egui::pos2(rect.left() + 2.0, icon_rect.bottom() + 2.0),
        egui::pos2(rect.right() - 2.0, rect.bottom()),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(name_rect)
            .layout(Layout::top_down(Align::Center)),
    );
    child.set_clip_rect(ui.clip_rect().intersect(rect));
    child.add(
        egui::Label::new(
            RichText::new(item.title.clone())
                .size(12.0)
                .color(if active {
                    theme::brand()
                } else {
                    theme::text_primary()
                }),
        )
        .truncate(),
    );
    response
}

/// 顶部 / 底部话题栏的一项（横向 cell）：20pt 图标 + 14pt 标题、32pt 高。
/// 选中只把图标和文字染成强调色，不画实心胶囊（卡片由外层 island 负责）。
pub fn chip(ui: &mut Ui, item: &TopicItem, active: bool) -> egui::Response {
    let measure = ui.painter().layout_no_wrap(
        item.title.clone(),
        egui::FontId::proportional(14.0),
        Color32::PLACEHOLDER,
    );
    let width = 20.0 + 6.0 + measure.size().x + 12.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect.shrink2(Vec2::new(2.0, 2.0)), 8.0, theme::list_hover());
    }
    let icon_rect = Rect::from_center_size(
        egui::pos2(rect.left() + 6.0 + 10.0, rect.center().y),
        Vec2::splat(20.0),
    );
    avatar_tinted(ui, icon_rect, item, active.then_some(theme::brand()));
    let fg = if active {
        theme::brand()
    } else {
        theme::text_primary()
    };
    let text =
        ui.painter()
            .layout_no_wrap(item.title.clone(), egui::FontId::proportional(14.0), fg);
    ui.painter().galley(
        egui::pos2(
            icon_rect.right() + 4.0,
            rect.center().y - text.size().y * 0.5,
        ),
        text,
        fg,
    );
    response
}

/// 「所有消息」入口（话题面板第一行）：灰色对话气泡 + 标题/时间 + 最后一条消息预览 + 未读。
///
/// 话题列表顶部那行「所有消息」：点它回到会话的「全部消息」视图。
pub fn all_messages_row(
    ui: &mut Ui,
    title: &str,
    preview: &str,
    time: &str,
    unread: i32,
    muted: bool,
    active: bool,
) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::click());
    let body = Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.bottom() - 2.0));
    paint_row_background(ui, body, active, response.hovered());
    let avatar_rect = Rect::from_min_size(
        egui::pos2(body.left() + PAD_X, body.top() + PAD_Y),
        Vec2::splat(AVATAR),
    );
    // 「所有消息」用深色对话气泡块（黑底白色气泡）。
    ui.painter().rect_filled(
        avatar_rect,
        (AVATAR * 0.25).round() as u8,
        theme::text_muted(),
    );
    icons::paint(
        ui,
        Icon::MessageSquare,
        avatar_rect.shrink(10.0),
        Color32::WHITE,
    );
    let content_left = avatar_rect.right() + 10.0;
    let content_right = body.right() - PAD_X;
    let time_galley = ui.painter().layout_no_wrap(
        time.to_owned(),
        egui::FontId::proportional(12.0),
        theme::text_faint(),
    );
    let right_x = content_right - time_galley.size().x;
    let line_top = body.top() + PAD_Y;
    if !time.is_empty() {
        ui.painter().galley(
            egui::pos2(right_x, line_top + 10.0 - time_galley.size().y * 0.5),
            time_galley,
            theme::text_faint(),
        );
    }
    let text_rect = Rect::from_min_max(
        egui::pos2(content_left, line_top),
        egui::pos2(right_x - 4.0, body.bottom() - 6.0),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(text_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(ui.clip_rect().intersect(body));
    child.add(
        egui::Label::new(RichText::new(title).size(14.0).color(theme::text_primary())).truncate(),
    );
    if !preview.is_empty() {
        child.add_space(2.0);
        child.add(
            egui::Label::new(RichText::new(preview).size(12.0).color(theme::text_muted()))
                .truncate(),
        );
    }
    if unread > 0 {
        unread_badge(ui, content_right, line_top + 27.0, unread, muted);
    }
    response
}

/// 竖向话题列表第一项「全部」伪条目：点击回「消息视图」（不带 topic）。
pub fn all_topics_row(ui: &mut Ui, active: bool) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 52.0), Sense::click());
    let body = rect.shrink2(Vec2::new(10.0, 2.0));
    paint_row_background(ui, body, active, response.hovered());
    let icon_rect = Rect::from_min_size(
        egui::pos2(body.left() + 6.0, body.top() + 10.0),
        Vec2::splat(32.0),
    );
    ui.painter().rect_filled(icon_rect, 8.0, theme::divider());
    icons::paint(
        ui,
        Icon::MessagesSquare,
        icon_rect.shrink(8.0),
        theme::text_muted(),
    );
    let galley = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned("AllTopicsShort"),
        egui::FontId::proportional(14.0),
        theme::text_primary(),
    );
    ui.painter().galley(
        egui::pos2(
            icon_rect.right() + 10.0,
            body.center().y - galley.size().y * 0.5,
        ),
        galley,
        theme::text_primary(),
    );
    response
}

/// 「全部」横向项（顶部 / 底部栏第一项）：20pt 双气泡 + 14pt 文字，选中染强调色。
pub fn all_topics_chip(ui: &mut Ui, active: bool) -> egui::Response {
    let label = crate::i18n::tr_owned("AllTopicsShort");
    let measure = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(14.0),
        Color32::PLACEHOLDER,
    );
    let width = 20.0 + 6.0 + measure.size().x + 12.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect.shrink2(Vec2::new(2.0, 2.0)), 8.0, theme::list_hover());
    }
    let fg = if active {
        theme::brand()
    } else {
        theme::text_muted()
    };
    let icon_rect = Rect::from_center_size(
        egui::pos2(rect.left() + 6.0 + 10.0, rect.center().y),
        Vec2::splat(20.0),
    );
    icons::paint(ui, Icon::MessagesSquare, icon_rect, fg);
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), egui::FontId::proportional(14.0), fg);
    ui.painter().galley(
        egui::pos2(
            icon_rect.right() + 4.0,
            rect.center().y - text.size().y * 0.5,
        ),
        text,
        fg,
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::topics::TopicId;

    #[test]
    fn direct_message_topic_draws_circular_user_avatar() {
        let item = TopicItem {
            id: TopicId::DirectMessages(7),
            title: "阿泽".into(),
            ..TopicItem::default()
        };
        assert_eq!(avatar_radius_pct(&item), 100);
    }

    #[test]
    fn forum_topic_keeps_square_icon_tile() {
        let item = TopicItem {
            id: TopicId::Forum(3),
            title: "公告".into(),
            ..TopicItem::default()
        };
        assert_eq!(avatar_radius_pct(&item), 25);
    }
}
