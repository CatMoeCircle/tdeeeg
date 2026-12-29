//! 外观设置页的补充区块。
//!
//! 由 settings_appearance 独占维护；settings_page.rs 的 appearance_page / theme_page /
//! wallpaper_page 会在对应位置调用下面这些函数，把区块插进页面。
//!
//! 约定：用 dialog / 弹出层的选项这里一律用「行内展开面板 / 行内表单」
//! （不弹浮动窗口，方便截图验收）；本地图片与壁纸通过系统文件选择器读取真实路径。

use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::paint::Rgb;
use crate::settings::appearance::{AppearanceExtra, SemanticSlot, UnreadCountMode};
use crate::settings::{ArchivePosition, FolderStyle, Settings, Wallpaper};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::PreviewAccount;

// ── 固定色（语义色调色板 / 入口图标磁贴，小面积装饰，和现有页面一致）──
const SEMANTIC_PALETTE: [Rgb; 8] = [
    Rgb::from_rgb(0x2b, 0xa4, 0x71), // 成功绿
    Rgb::from_rgb(0x0d, 0x94, 0x88), // 青
    Rgb::from_rgb(0x2a, 0xab, 0xee), // Telegram 蓝
    Rgb::from_rgb(0xe3, 0x73, 0x18), // 警告橙
    Rgb::from_rgb(0xd5, 0x49, 0x41), // 危险红
    Rgb::from_rgb(0x7c, 0x3a, 0xed), // 紫
    Rgb::from_rgb(0xec, 0x48, 0x99), // 粉
    Rgb::from_rgb(0x64, 0x74, 0x8b), // 石板灰
];

// ── 聊天页面（「聊天页面」）────────────────

/// 行内文字标签（占位宽高，用于水平排列）。
fn inline_label(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let text = crate::i18n::tr_owned(text);
    let g = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(g.size().x, g.size().y.max(18.0)), Sense::hover());
    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - g.size().y * 0.5),
        g,
        color,
    );
}

/// 单行文本（超宽截断加省略号）。
fn text_truncated(ui: &Ui, pos: Pos2, text: &str, size: f32, color: Color32, max_w: f32) {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w.max(8.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos, g, color);
}

/// 聊天页面：消息气泡 / 字体 / 缩放 / 媒体 / 贴纸 / 表情面板。
pub fn message_sections(
    ui: &mut Ui,
    settings: &mut Settings,
    changed: &mut bool,
    account: &PreviewAccount,
) {
    let extra = &mut settings.appearance_extra;

    kit::section_header(ui, "own.common.chat_page");
    ui.add_space(4.0);

    // 预览卡
    let body_bg = if theme::is_dark() {
        Color32::from_rgb(0x1c, 0x1c, 0x1c)
    } else {
        Color32::from_rgb(0xf5, 0xf5, 0xf5)
    };
    crate::ui::pages::settings_page::preview_card(
        ui,
        "own.common.message_bubbles",
        body_bg,
        |ui| {
            bubble_preview(ui, &*extra, account);
        },
    );
    ui.add_space(16.0);

    // 消息显示选项（卡片 rounded-lg border divide-y）
    let c = kit::card(ui, |ui| {
        let local = message_rows(ui, &mut *extra);
        ui.add_space(4.0);
        local
    });
    *changed |= c;
}

/// 消息气泡 / 字体 / 缩放 / 媒体 / 贴纸尺寸 / bot 命令。
fn message_rows(ui: &mut Ui, extra: &mut AppearanceExtra) -> bool {
    let mut changed = false;

    // 消息圆角 0..=24px
    let mut radius = extra.message_corner_radius();
    if kit::slider_row_u8(
        ui,
        &crate::i18n::tr("BubbleRadius", "BubbleRadius"),
        None,
        &mut radius,
        0..=24,
        "px",
    ) {
        extra.message_corner_radius = Some(radius);
        changed = true;
    }
    kit::divider(ui);

    // 4 角对称
    if kit::switch_row(ui, "4 角对称", None, &mut extra.message_corner_symmetrical) {
        changed = true;
    }
    kit::divider(ui);

    // 字体大小 11..=20px：离散档位（每 1px 一档，显示刻度；拖动时气泡显示目标档位，松手吸附）。
    // 范围 / 步进 / 默认值与旧行为一致，仅显式走 SliderConfig::discrete 的吸附交互。
    let mut font = extra.message_font_size();
    if kit::slider_row_u8_configured(
        ui,
        "字体大小",
        None,
        &mut font,
        11..=20,
        "px",
        kit::SliderConfig::discrete(kit::SliderStops::Uniform(1.0)),
    ) {
        extra.message_font_size = Some(font);
        changed = true;
    }
    kit::divider(ui);

    // 消息整体缩放 80%..=120%
    let mut scale = extra.message_scale_pct();
    if kit::slider_row_u8(ui, "消息整体比例缩放", None, &mut scale, 80..=120, "%") {
        extra.message_scale_pct = Some(scale);
        changed = true;
    }
    kit::divider(ui);

    // 媒体尺寸系数 60%..=120%
    let mut media = extra.media_scale_pct();
    if kit::slider_row_u8(
        ui,
        "媒体尺寸比例",
        Some("own.settings-misc.affects_media_only_not_text"),
        &mut media,
        60..=120,
        "%",
    ) {
        extra.media_scale_pct = Some(media);
        changed = true;
    }
    kit::divider(ui);

    // 贴纸大小 96..=320px（步进 4）
    let mut sticker = extra.sticker_size();
    if kit::slider_row_u32(ui, "贴纸大小", None, &mut sticker, 96..=320, 4.0, "px") {
        extra.sticker_size = Some(sticker);
        changed = true;
    }
    kit::divider(ui);

    // 点击 bot 命令添加到输入框
    if kit::switch_row(
        ui,
        "点击机器人命令添加到输入框",
        Some("own.settings-misc.copies_the_command_when_off"),
        &mut extra.bot_command_insert,
    ) {
        changed = true;
    }

    changed
}

/// 预览里的「我」：getMe 之前显示名为空，空标题会让 avatars::paint 连首字母都不画，
/// 所以统一兜底成「我」。
fn self_name<'a>(account: &PreviewAccount<'a>) -> &'a str {
    let name = account.name.trim();
    if name.is_empty() {
        "own.common.me"
    } else {
        name
    }
}

/// 聊天页面预览卡：他人消息（头像 + 名字 + 气泡）、自己消息、贴纸消息，
/// 圆角 / 字体 / 缩放 / 贴纸尺寸 / 时间胶囊实时反映（对照 AppearanceSettings 预览卡）。
fn bubble_preview(ui: &mut Ui, extra: &AppearanceExtra, account: &PreviewAccount) {
    let width = ui.available_width();
    let radius = extra.message_corner_radius();
    let text_size = extra.message_font_size() as f32 * extra.message_scale_pct() as f32 / 100.0;
    let symmetrical = extra.message_corner_symmetrical;
    // 单条消息：入站尾部在左下，出站尾部在右下，与聊天区气泡共用同一套规则。
    let in_corners =
        crate::ui::pages::message::bubble_corners(radius, symmetrical, false, true, true);
    let out_corners =
        crate::ui::pages::message::bubble_corners(radius, symmetrical, true, true, true);

    // ── 他人消息：36px 头像贴底 + 气泡（宽度贴合文案， max-w-70%）──
    let in_text =
        crate::i18n::tr_owned("own.common.this_is_a_preview_of_a_message_from_someone_else");
    let in_text_w = ui
        .painter()
        .layout_no_wrap(
            in_text.clone(),
            FontId::proportional(text_size),
            theme::text_primary(),
        )
        .size()
        .x;
    let in_w = (in_text_w + 24.0).min(width * 0.74).max(140.0);
    // 气泡宽度超过 max-w 时文案自动换行。
    let in_text_g = widgets::wrap_galley_raw(
        ui,
        &in_text,
        text_size,
        theme::text_primary(),
        (in_w - 24.0).max(40.0),
    );
    let in_h = 26.0 + in_text_g.size().y + 8.0;
    let row_h = in_h.max(36.0);
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::hover());
    let avatar = Rect::from_min_size(
        Pos2::new(row.left(), row.bottom() - 36.0),
        Vec2::splat(36.0),
    );
    avatars::paint(
        ui,
        avatar,
        self_name(account),
        account.accent,
        account.photo,
        100,
        false,
        Priority::Low,
    );
    let incoming = Rect::from_min_size(
        Pos2::new(avatar.right() + 8.0, row.bottom() - in_h),
        Vec2::new(in_w, in_h),
    );
    ui.painter()
        .rect_filled(incoming, in_corners, theme::card_bg());
    ui.painter().rect_stroke(
        incoming,
        in_corners,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    crate::ui::pages::message::paint_bubble_tail(
        ui,
        incoming,
        theme::card_bg(),
        radius,
        symmetrical,
        false,
        true,
        Stroke::new(1.0, theme::divider()),
    );
    widgets::text(
        ui,
        Pos2::new(incoming.left() + 12.0, incoming.top() + 8.0),
        "own.common.me",
        12.0,
        theme::brand(),
    );
    widgets::paint_wrapped(
        ui,
        Pos2::new(incoming.left() + 12.0, incoming.top() + 26.0),
        &in_text_g,
        theme::text_primary(),
    );

    ui.add_space(12.0);

    // ── 自己消息：右对齐（预览底色 #e3fee0）──
    let out_text = crate::i18n::tr_owned("own.common.this_is_a_preview_of_a_message_you_sent");
    let out_text_w = ui
        .painter()
        .layout_no_wrap(
            out_text.clone(),
            FontId::proportional(text_size),
            theme::text_primary(),
        )
        .size()
        .x;
    let out_w = (out_text_w + 24.0).min(width * 0.74).max(120.0);
    let out_text_g = widgets::wrap_galley_raw(
        ui,
        &out_text,
        text_size,
        theme::text_primary(),
        (out_w - 24.0).max(40.0),
    );
    let out_h = 16.0 + out_text_g.size().y;
    let (out_row, _) = ui.allocate_exact_size(Vec2::new(width, out_h), Sense::hover());
    let outgoing = Rect::from_min_size(
        Pos2::new(out_row.right() - out_w, out_row.top()),
        Vec2::new(out_w, out_h),
    );
    let out_fill = if theme::is_dark() {
        Color32::from_rgb(0x2f, 0x4a, 0x3a)
    } else {
        Color32::from_rgb(0xe3, 0xfe, 0xe0)
    };
    ui.painter().rect_filled(outgoing, out_corners, out_fill);
    crate::ui::pages::message::paint_bubble_tail(
        ui,
        outgoing,
        out_fill,
        radius,
        symmetrical,
        true,
        true,
        Stroke::NONE,
    );
    widgets::paint_wrapped(
        ui,
        Pos2::new(outgoing.left() + 12.0, outgoing.top() + 8.0),
        &out_text_g,
        theme::text_primary(),
    );

    ui.add_space(12.0);

    // ── 贴纸消息：尺寸跟随设置 + 右下角时间胶囊 ──
    let sticker_size = ((extra.sticker_size() as f32 / 320.0) * 96.0).clamp(48.0, 96.0);
    let (s_row, _) = ui.allocate_exact_size(Vec2::new(width, sticker_size), Sense::hover());
    let s_av = Rect::from_min_size(
        Pos2::new(s_row.left(), s_row.bottom() - 36.0),
        Vec2::splat(36.0),
    );
    avatars::paint(
        ui,
        s_av,
        self_name(account),
        account.accent,
        account.photo,
        100,
        false,
        Priority::Low,
    );
    let sticker = Rect::from_min_size(
        Pos2::new(s_av.right() + 8.0, s_row.top()),
        Vec2::splat(sticker_size),
    );
    ui.painter().rect_filled(sticker, 12.0, theme::brand_soft());
    icons::paint(
        ui,
        Icon::Smile,
        sticker.shrink(sticker_size * 0.26),
        Color32::from_rgb(0xec, 0xa8, 0x15),
    );
    // 贴纸右下角时间胶囊常显。
    // 本端不提供「隐藏贴纸发送时间」开关。
    {
        let g = ui.painter().layout_no_wrap(
            "12:00".to_owned(),
            FontId::proportional(10.0),
            Color32::WHITE,
        );
        let chip_w = g.size().x + 10.0;
        let chip = Rect::from_min_size(
            Pos2::new(sticker.right() - chip_w - 6.0, sticker.bottom() - 20.0),
            Vec2::new(chip_w, 15.0),
        );
        ui.painter()
            .rect_filled(chip, 6.0, Color32::from_black_alpha(150));
        ui.painter().galley(
            Pos2::new(
                chip.center().x - g.size().x * 0.5,
                chip.center().y - g.size().y * 0.5,
            ),
            g,
            Color32::WHITE,
        );
    }
}

// ── 分组文件夹样式补充（「分组文件夹样式」内的滚动切换分组）─────

/// C. 分组文件夹样式（区块标题 + 预览卡[样式选择 + 分组栏] + 显示选项卡 + 说明）。
pub fn folder_style_extra(ui: &mut Ui, settings: &mut Settings, changed: &mut bool) {
    let show_unread = settings.show_folder_unread;
    let show_icons = settings.show_folder_icons;
    let messages_mode = settings.appearance_extra.unread_count_mode == UnreadCountMode::Messages;
    let extra = &mut settings.appearance_extra;

    kit::section_header(ui, "分组文件夹样式");
    ui.add_space(4.0);

    let subtitle = match settings.folder_style {
        FolderStyle::Soft => "Telegram",
        FolderStyle::Tabs => "own.common.tabs_style",
        FolderStyle::Pills => "own.common.pills_style",
        FolderStyle::Text => "AccDescrIVTextStyle",
    };
    let body_bg = if theme::is_dark() {
        Color32::from_rgb(0x11, 0x18, 0x27)
    } else {
        Color32::WHITE
    };
    let active_id = ui.make_persistent_id("folder_preview_active");
    let mut active = ui.data(|d| d.get_temp::<usize>(active_id).unwrap_or(0));
    let mut style = settings.folder_style;
    crate::ui::pages::settings_page::preview_card(ui, subtitle, body_bg, |ui| {
        // 样式选择（bg-gray-100 rounded-lg p-1 w-fit，集成在预览卡内）
        style_selector(ui, &mut style);
        ui.add_space(16.0);
        folder_tabbar(
            ui,
            style,
            &mut active,
            show_unread,
            show_icons,
            messages_mode,
        );
    });
    if style != settings.folder_style {
        settings.folder_style = style;
        *changed = true;
    }
    ui.data_mut(|d| d.insert_temp(active_id, active));
    ui.add_space(16.0);

    // 分组栏显示选项（rounded-lg 卡片 divide-y + 卡片下方说明）
    let c = kit::card(ui, |ui| {
        let mut local = false;
        ui.add_space(4.0);
        if kit::switch_row(
            ui,
            "显示未读消息计数器",
            None,
            &mut settings.show_folder_unread,
        ) {
            local = true;
        }
        if settings.show_folder_unread {
            kit::divider(ui);
            let mut messages = extra.unread_count_mode == UnreadCountMode::Messages;
            if kit::switch_row(ui, "BadgeNumberUnread", None, &mut messages) {
                extra.unread_count_mode = if messages {
                    UnreadCountMode::Messages
                } else {
                    UnreadCountMode::Chats
                };
                local = true;
            }
        }
        kit::divider(ui);
        if kit::switch_row(
            ui,
            "own.common.show_folder_icons",
            None,
            &mut settings.show_folder_icons,
        ) {
            local = true;
        }
        kit::divider(ui);
        if kit::switch_row(
            ui,
            "own.common.scroll_to_edge_to_switch_folders",
            None,
            &mut extra.scroll_switch_folder,
        ) {
            local = true;
        }
        ui.add_space(4.0);
        local
    });
    *changed |= c;
}

/// 预览卡内的样式选择器（4 档分段按钮）。
fn style_selector(ui: &mut Ui, style: &mut FolderStyle) {
    // 统一走全局「品牌实心胶囊」分段控件（kit::segment_compact）。
    let tabs_label = crate::i18n::tr("TopicsLayoutTabs", "TopicsLayoutTabs");
    let pills_label = crate::i18n::tr_owned("own.common.pills");
    let text_label = crate::i18n::tr("Text", "Text");
    let labels = [
        "Telegram",
        tabs_label.as_str(),
        pills_label.as_str(),
        text_label.as_str(),
    ];
    let mut idx = style.index();
    if kit::segment_compact(ui, "folder_style_seg", &labels, &mut idx) {
        *style = FolderStyle::from_index(idx);
    }
}

struct FolderTabPreview {
    name: String,
    unread_chats: u32,
    unread_messages: u32,
    icon: Icon,
}

/// 分组栏预览：soft / tabs / pills / text 四种变体（对照 SlidingTabBar 与 §5 规格）。
fn folder_tabbar(
    ui: &mut Ui,
    style: FolderStyle,
    active: &mut usize,
    show_unread: bool,
    show_icons: bool,
    messages_mode: bool,
) {
    let tabs = [
        FolderTabPreview {
            name: crate::i18n::tr_owned("SuggestStickersAll"),
            unread_chats: 5,
            unread_messages: 18,
            icon: Icon::Chat,
        },
        FolderTabPreview {
            name: crate::i18n::tr_owned("own.common.private"),
            unread_chats: 2,
            unread_messages: 7,
            icon: Icon::UserRound,
        },
        FolderTabPreview {
            name: crate::i18n::tr_owned("FilterGroups"),
            unread_chats: 8,
            unread_messages: 24,
            icon: Icon::Contacts,
        },
        FolderTabPreview {
            name: crate::i18n::tr_owned("FilterChannels"),
            unread_chats: 3,
            unread_messages: 9,
            icon: Icon::Megaphone,
        },
    ];
    let m = crate::ui::components::folder_bar::metrics(style);
    let font = FontId::proportional(m.text);
    let measure = |ui: &Ui, text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), theme::text_muted())
            .size()
            .x
    };
    let mut widths = [0.0_f32; 4];
    for (i, tab) in tabs.iter().enumerate() {
        let icon_visible = show_icons && (style == FolderStyle::Soft || i == *active);
        let badge_visible = show_unread && (style == FolderStyle::Soft || i == *active);
        let unread = if messages_mode {
            tab.unread_messages
        } else {
            tab.unread_chats
        };
        let badge_w = badge_visible.then(|| {
            crate::ui::components::folder_bar::tab_badge_width(ui, &unread.to_string(), &m)
        });
        widths[i] = crate::ui::components::folder_bar::tab_width(
            measure(ui, &tab.name),
            badge_w,
            icon_visible,
            &m,
        );
    }
    let gap = crate::ui::components::folder_bar::tab_gap(style);
    let total = widths.iter().sum::<f32>() + gap * 3.0;
    let container_h = crate::ui::components::folder_bar::bar_height(style);
    let (crect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), container_h), Sense::hover());
    // 容器类 mx-1 + 圆角胶囊，块级宽度占满父级 → 标签从左侧开始，不是居中悬浮。
    let frame = Rect::from_min_max(
        Pos2::new(crect.left() + 4.0, crect.top()),
        Pos2::new(crect.right() - 4.0, crect.bottom()),
    );
    // 外框：所有变体共用 36pt 玻璃胶囊，与对话列表 / 资料页的 chat_bar 同一几何。
    ui.painter()
        .rect_filled(frame, container_h * 0.5, theme::glass_surface());
    ui.painter().rect_stroke(
        frame,
        container_h * 0.5,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let _ = total;
    let inset = crate::ui::components::folder_bar::CAPSULE_INSET;
    let inner_h = crate::ui::components::folder_bar::INNER_H;
    let mut x = frame.left() + inset;
    let mut changed_active = None;
    for (i, tab) in tabs.iter().enumerate() {
        let w = widths[i];
        let tab_rect =
            Rect::from_min_size(Pos2::new(x, frame.top() + inset), Vec2::new(w, inner_h));
        let resp = ui.interact(
            tab_rect,
            ui.scope_id().with(("folder_tab_preview", i)),
            Sense::click(),
        );
        let is_active = i == *active;
        if is_active {
            match style {
                FolderStyle::Soft => {
                    ui.painter().rect_filled(
                        tab_rect,
                        tab_rect.height() * 0.5,
                        theme::brand_soft(),
                    );
                }
                FolderStyle::Tabs => {
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            Pos2::new(tab_rect.left() + 6.0, frame.bottom() - 2.0),
                            Vec2::new((tab_rect.width() - 12.0).max(8.0), 2.0),
                        ),
                        1.0,
                        theme::brand(),
                    );
                }
                FolderStyle::Pills => {}
                FolderStyle::Text => {}
            }
        }
        if style == FolderStyle::Pills {
            let fill = if is_active {
                theme::brand()
            } else if resp.hovered() {
                theme::list_selected()
            } else {
                theme::list_hover()
            };
            ui.painter()
                .rect_filled(tab_rect, tab_rect.height() * 0.5, fill);
        }
        let icon_visible = show_icons && (style == FolderStyle::Soft || is_active);
        let badge_visible = show_unread && (style == FolderStyle::Soft || is_active);
        let ink = if style == FolderStyle::Pills && is_active {
            Color32::WHITE
        } else if is_active {
            theme::brand()
        } else {
            theme::text_muted()
        };
        let mut tx = tab_rect.left() + m.pad_x;
        if icon_visible {
            let icon_rect = Rect::from_center_size(
                Pos2::new(
                    tx + m.icon * 0.5 - m.icon_optical_inset,
                    tab_rect.center().y,
                ),
                Vec2::splat(m.icon),
            );
            icons::paint(ui, tab.icon, icon_rect, ink);
            tx += m.icon + m.icon_gap;
        }
        widgets::text(
            ui,
            Pos2::new(tx, tab_rect.center().y - m.text * 0.6),
            &tab.name,
            m.text,
            ink,
        );
        tx += measure(ui, &tab.name) + m.badge_gap;
        if badge_visible {
            let badge_fill = if is_active || style == FolderStyle::Soft {
                theme::brand()
            } else {
                theme::BADGE_GRAY
            };
            let unread = if messages_mode {
                tab.unread_messages
            } else {
                tab.unread_chats
            };
            let unread_text = unread.to_string();
            let badge_w = crate::ui::components::folder_bar::tab_badge_width(ui, &unread_text, &m);
            let badge = Rect::from_min_size(
                Pos2::new(tx, tab_rect.center().y - m.badge_h * 0.5),
                Vec2::new(badge_w, m.badge_h),
            );
            ui.painter().rect_filled(badge, m.badge_h * 0.5, badge_fill);
            let g = ui.painter().layout_no_wrap(
                unread_text,
                FontId::proportional(m.badge_text),
                Color32::WHITE,
            );
            ui.painter().galley(
                Pos2::new(
                    badge.center().x - g.size().x * 0.5,
                    badge.center().y - g.size().y * 0.5,
                ),
                g,
                Color32::WHITE,
            );
        }
        if resp.clicked() && !is_active {
            changed_active = Some(i);
        }
        x += w + gap;
    }
    if let Some(i) = changed_active {
        *active = i;
    }
}

// ── 聊天列表补充 ───────────────────────────────────────────

/// D. 聊天列表（区块标题 + 会话行预览卡 + 选项卡）。
pub fn chat_list_extra(
    ui: &mut Ui,
    settings: &mut Settings,
    changed: &mut bool,
    account: &PreviewAccount,
) {
    let show_mini = settings.show_sender_mini_avatar;
    let unread_99 = settings.unread_99_plus;
    let avatar_radius = settings.avatar_radius;
    let badge_left = settings.appearance_extra.badge_on_left;
    let muted_only = settings.appearance_extra.badge_on_left_muted_only;
    let extra = &mut settings.appearance_extra;

    kit::section_header(ui, "own.common.chat_list");
    ui.add_space(4.0);
    let body_bg = if theme::is_dark() {
        Color32::from_rgb(0x11, 0x18, 0x27)
    } else {
        Color32::WHITE
    };
    crate::ui::pages::settings_page::preview_card(ui, "own.common.chat_list", body_bg, |ui| {
        chat_row_preview(
            ui,
            avatar_radius,
            show_mini,
            badge_left,
            muted_only,
            unread_99,
            account,
        );
    });
    ui.add_space(16.0);

    let c = kit::card(ui, |ui| {
        let mut local = false;
        ui.add_space(4.0);

        // 头像圆角角度 0..=100（步进 5）
        let mut avatar = settings.avatar_radius;
        if kit::slider_row_u8(
            ui,
            "own.common.avatar_corner_radius",
            Some("own.settings-misc.square_100_circle"),
            &mut avatar,
            0..=100,
            "",
        ) {
            settings.avatar_radius = avatar;
            local = true;
        }
        kit::divider(ui);

        // 话题模式头像跟随圆角（行首 28px 紫色方块头像预览）
        if forum_avatar_row(
            ui,
            &mut extra.forum_avatar_follows_radius,
            settings.avatar_radius,
        ) {
            local = true;
        }
        kit::divider(ui);

        if kit::switch_row(
            ui,
            "最后消息前显示发送者迷你头像",
            None,
            &mut settings.show_sender_mini_avatar,
        ) {
            local = true;
        }
        kit::divider(ui);

        if kit::switch_row(
            ui,
            "own.common.show_unread_badge_on_the_left",
            None,
            &mut extra.badge_on_left,
        ) {
            local = true;
        }
        if extra.badge_on_left
            && switch_row_sub(
                ui,
                "own.common.muted_chats_only",
                None,
                &mut extra.badge_on_left_muted_only,
            )
        {
            local = true;
        }
        kit::divider(ui);

        if kit::switch_row(
            ui,
            "own.common.99_unread_badge",
            None,
            &mut settings.unread_99_plus,
        ) {
            local = true;
        }
        kit::divider(ui);

        // 归档位置：3 个按钮
        ui.add_space(8.0);
        let (label, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
        widgets::text(
            ui,
            Pos2::new(label.left() + 16.0, label.top() + 1.0),
            "own.common.archive_position",
            14.0,
            theme::text_muted(),
        );
        ui.add_space(2.0);
        let compact_archive = crate::ui::narrow_full_bleed(ui.ctx());
        if archive_position_buttons(ui, &mut settings.archive_position, compact_archive) {
            local = true;
        }
        ui.add_space(8.0);
        local
    });
    *changed |= c;
}

/// 会话行预览（p-2 行 + 44px 头像 + 名称/时间 + 预览文本/角标）。
fn chat_row_preview(
    ui: &mut Ui,
    radius: u8,
    show_mini: bool,
    badge_left: bool,
    muted_only: bool,
    unread_99: bool,
    account: &PreviewAccount,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 72.0), Sense::hover());
    let row = Rect::from_min_size(
        Pos2::new(rect.left() + 4.0, rect.top() + 4.0),
        Vec2::new(rect.width() - 8.0, 64.0),
    );
    ui.painter().rect_filled(row, 8.0, theme::card_bg());
    let avatar = Rect::from_min_size(
        Pos2::new(row.left() + 8.0, row.top() + 8.0),
        Vec2::splat(44.0),
    );
    avatars::paint(
        ui,
        avatar,
        self_name(account),
        account.accent,
        account.photo,
        radius,
        false,
        Priority::Low,
    );
    let x = avatar.right() + 12.0;
    widgets::text(
        ui,
        Pos2::new(x, row.top() + 8.0),
        "own.common.me",
        14.0,
        theme::text_primary(),
    );
    let time = ui.painter().layout_no_wrap(
        "09:47".to_owned(),
        FontId::proportional(12.0),
        theme::text_faint(),
    );
    ui.painter().galley(
        Pos2::new(row.right() - 8.0 - time.size().x, row.top() + 10.0),
        time,
        theme::text_faint(),
    );

    let y2 = row.top() + 38.0;
    let mut tx = x;
    let show_left = badge_left && !muted_only;
    let unread = if unread_99 {
        "99+".to_owned()
    } else {
        "12345".to_owned()
    };
    if show_left {
        widgets::text(
            ui,
            Pos2::new(tx, y2),
            &format!("[{unread}]"),
            12.0,
            theme::brand(),
        );
        tx += 46.0;
    }
    if show_mini {
        avatars::paint(
            ui,
            Rect::from_min_size(Pos2::new(tx, y2 - 2.0), Vec2::splat(16.0)),
            self_name(account),
            account.accent,
            account.photo,
            radius,
            false,
            Priority::Low,
        );
        tx += 20.0;
        widgets::text(
            ui,
            Pos2::new(tx, y2),
            "own.settings-misc.me",
            12.0,
            theme::text_faint(),
        );
        tx += 24.0;
    }
    widgets::text(
        ui,
        Pos2::new(tx, y2),
        "BotShareMessagePreview",
        12.0,
        theme::text_muted(),
    );

    if !show_left {
        let g =
            ui.painter()
                .layout_no_wrap(unread.clone(), FontId::proportional(11.0), Color32::WHITE);
        let w = (g.size().x + 12.0).max(20.0);
        let badge = Rect::from_min_size(
            Pos2::new(row.right() - 8.0 - w, row.top() + 36.0),
            Vec2::new(w, 20.0),
        );
        ui.painter().rect_filled(badge, 10.0, theme::badge());
        ui.painter().galley(
            Pos2::new(
                badge.center().x - g.size().x * 0.5,
                badge.center().y - g.size().y * 0.5,
            ),
            g,
            Color32::WHITE,
        );
    }
}

/// 「话题模式头像跟随圆角」行：行首 28px 紫色方块头像 + 开关。
fn forum_avatar_row(ui: &mut Ui, value: &mut bool, radius_pct: u8) -> bool {
    let before = *value;
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 10.0, theme::list_hover());
    }
    let av = Rect::from_min_size(
        Pos2::new(rect.left() + 16.0, rect.top() + 12.0),
        Vec2::splat(28.0),
    );
    let pct = if *value { radius_pct } else { 25 };
    ui.painter().rect_filled(
        av,
        14.0 * pct.min(100) as f32 / 100.0,
        Color32::from_rgb(0xbf, 0x83, 0xf8),
    );
    let g = ui
        .painter()
        .layout_no_wrap("T".to_owned(), FontId::proportional(12.5), Color32::WHITE);
    ui.painter().galley(
        Pos2::new(
            av.center().x - g.size().x * 0.5,
            av.center().y - g.size().y * 0.5,
        ),
        g,
        Color32::WHITE,
    );
    widgets::text(
        ui,
        Pos2::new(av.right() + 12.0, rect.center().y - 9.0),
        "own.common.forum_avatars_follow_radius",
        14.0,
        theme::text_primary(),
    );
    // 右侧开关（手画，整行可点）
    let sw = Rect::from_center_size(
        Pos2::new(rect.right() - 12.0 - 19.0, rect.center().y),
        Vec2::new(38.0, 22.0),
    );
    let track = if *value {
        theme::brand()
    } else if theme::is_dark() {
        Color32::from_rgb(0x55, 0x5a, 0x60)
    } else {
        Color32::from_rgb(0xc7, 0xcb, 0xd1)
    };
    ui.painter().rect_filled(sw, 11.0, track);
    let knob_x = if *value {
        sw.right() - 11.0
    } else {
        sw.left() + 11.0
    };
    widgets::hover_shadow(
        ui,
        Rect::from_center_size(Pos2::new(knob_x, sw.center().y), Vec2::splat(18.0)),
        9.0,
    );
    ui.painter()
        .circle_filled(Pos2::new(knob_x, sw.center().y), 9.0, Color32::WHITE);
    if resp.clicked() {
        *value = !*value;
    }
    before != *value
}

/// 归档位置：桌面 3 个按钮；手机单栏没有侧边栏，收敛为「对话列表 / 隐藏」2 个。
fn archive_position_buttons(ui: &mut Ui, value: &mut ArchivePosition, narrow: bool) -> bool {
    // 统一走全局「品牌实心胶囊」分段控件（kit::segment_compact）。
    let labels: &[&str] = if narrow {
        &["own.settings-misc.chat_list", "HideAd"]
    } else {
        &["FilterAllChats", "TopicsSidebar", "HideAd"]
    };
    let all = ArchivePosition::options_for_layout(narrow);
    let effective = value.effective_for_layout(narrow);
    let mut idx = all.iter().position(|p| *p == effective).unwrap_or(0);
    if kit::segment_compact(ui, "archive_pos_seg", labels, &mut idx) {
        *value = all[idx];
        true
    } else {
        false
    }
}

/// 带左侧缩进竖线的子开关行（border-l-2 + pl-3 等价物）。
fn switch_row_sub(ui: &mut Ui, label: &str, desc: Option<&str>, value: &mut bool) -> bool {
    let left = ui.cursor().min.x;
    let top = ui.cursor().min.y;
    let changed = kit::switch_row(ui, &format!("  {label}"), desc, value);
    let bottom = ui.cursor().min.y;
    if bottom > top {
        let x = left + 16.0;
        ui.painter().rect_filled(
            Rect::from_min_max(Pos2::new(x, top + 10.0), Pos2::new(x + 2.0, bottom - 10.0)),
            1.0,
            theme::divider(),
        );
    }
    changed
}

// ── 主题补充：语义色 / 圆角 / 阴影 / 密度 ──────────────────

/// E. 语义色（ThemeSettings 语义色区块：标题 + 卡片行 + 说明）。
pub fn theme_extra(ui: &mut Ui, settings: &mut Settings, changed: &mut bool) {
    let extra = &mut settings.appearance_extra;
    kit::section_header(ui, "own.common.semantic_colors");
    ui.add_space(4.0);
    let c = kit::card(ui, |ui| {
        let mut local = false;
        ui.add_space(4.0);
        local |= semantic_row(
            ui,
            "own.common.success",
            &mut extra.success_color,
            theme::SUCCESS_RGB,
            SemanticSlot::Success,
            &mut extra.semantic_slot,
        );
        kit::divider(ui);
        local |= semantic_row(
            ui,
            "own.common.warning",
            &mut extra.warning_color,
            theme::WARNING_RGB,
            SemanticSlot::Warning,
            &mut extra.semantic_slot,
        );
        kit::divider(ui);
        local |= semantic_row(
            ui,
            "own.common.danger",
            &mut extra.error_color,
            theme::ERROR_RGB,
            SemanticSlot::Error,
            &mut extra.semantic_slot,
        );
        ui.add_space(4.0);
        local
    });
    *changed |= c;
    ui.add_space(8.0);
    crate::ui::pages::settings_page::hint(
        ui,
        "own.common.customize_success_warning_danger_leave_empty_to_use_defaults",
    );
}

/// 语义色行：左侧 32px 圆色块 + 标题/状态 + 右侧色块按钮与恢复链接；点击展开行内调色板。
fn semantic_row(
    ui: &mut Ui,
    label: &str,
    value: &mut Option<Rgb>,
    default: Rgb,
    slot: SemanticSlot,
    open: &mut SemanticSlot,
) -> bool {
    let mut changed = false;
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 10.0, theme::list_hover());
    }
    let color: Color32 = value.unwrap_or(default).into();
    let sw = Rect::from_center_size(
        Pos2::new(rect.left() + 16.0 + 16.0, rect.center().y),
        Vec2::splat(32.0),
    );
    ui.painter().circle_filled(sw.center(), 16.0, color);
    ui.painter()
        .circle_stroke(sw.center(), 16.0, Stroke::new(1.0, theme::divider()));
    widgets::text(
        ui,
        Pos2::new(sw.right() + 12.0, rect.top() + 12.0),
        label,
        14.0,
        theme::text_primary(),
    );
    let hint_text = if value.is_some() {
        "own.common.customized"
    } else {
        "own.common.using_default"
    };
    widgets::text(
        ui,
        Pos2::new(sw.right() + 12.0, rect.top() + 34.0),
        hint_text,
        12.0,
        theme::text_faint(),
    );
    let btn = Rect::from_center_size(
        Pos2::new(rect.right() - 16.0 - 18.0, rect.center().y),
        Vec2::splat(36.0),
    );
    ui.painter().rect_filled(btn, 8.0, color);
    ui.painter().rect_stroke(
        btn,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let mut link_clicked = false;
    if value.is_some() {
        let g = ui.painter().layout_no_wrap(
            crate::i18n::tr("Reset", "Reset"),
            FontId::proportional(12.0),
            theme::brand(),
        );
        let link = Rect::from_min_size(
            Pos2::new(btn.left() - 10.0 - g.size().x, rect.center().y - 8.0),
            Vec2::new(g.size().x, 16.0),
        );
        let lresp = ui.interact(
            link,
            ui.scope_id().with(("semantic_restore", label)),
            Sense::click(),
        );
        ui.painter()
            .galley(Pos2::new(link.left(), link.top()), g, theme::brand());
        if lresp.clicked() {
            *value = None;
            changed = true;
            link_clicked = true;
        }
    }
    if resp.clicked() && !link_clicked {
        *open = if *open == slot {
            SemanticSlot::None
        } else {
            slot
        };
    }
    if *open == slot {
        changed |= semantic_palette(ui, value);
    }
    changed
}

/// 行内调色板：8 个预设色 + 「使用默认」。
fn semantic_palette(ui: &mut Ui, value: &mut Option<Rgb>) -> bool {
    let mut changed = false;
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.spacing_mut().item_spacing.x = 6.0;
        for color in SEMANTIC_PALETTE {
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
            ui.painter().rect_filled(rect, 7.0, Color32::from(color));
            if *value == Some(color) {
                ui.painter().rect_stroke(
                    rect,
                    7.0,
                    Stroke::new(2.0, theme::text_primary()),
                    StrokeKind::Inside,
                );
            } else if resp.hovered() {
                ui.painter().rect_stroke(
                    rect,
                    7.0,
                    Stroke::new(1.5, theme::text_faint()),
                    StrokeKind::Inside,
                );
            }
            if resp.clicked() {
                *value = Some(color);
                changed = true;
            }
        }
        ui.add_space(6.0);
        if kit::small_button(ui, "使用默认", false) {
            *value = None;
            changed = true;
        }
    });
    ui.add_space(6.0);
    changed
}

// ── 对话壁纸补充：模糊 / 图片壁纸入口 / 已保存壁纸 ─────────

/// D. 已保存壁纸 + 深色模式下使用深色壁纸（WallpaperSettings 底部两块）。
pub fn wallpaper_extra(ui: &mut Ui, settings: &mut Settings, changed: &mut bool) {
    let extra = &mut settings.appearance_extra;
    if extra.sanitize_local_resources() {
        *changed = true;
    }

    // 当前壁纸也是真实本地资源，自动纳入已保存列表，避免设置页与列表脱节。
    let current = match settings.wallpaper {
        Wallpaper::Image => settings.wallpaper_image.as_ref(),
        Wallpaper::Video => settings.wallpaper_video.as_ref(),
        _ => None,
    };
    if let Some(path) = current {
        let value = path.display().to_string();
        if !extra.saved_wallpapers.contains(&value) {
            extra.saved_wallpapers.push(value);
            if extra.saved_wallpaper_selected.is_none() {
                extra.saved_wallpaper_selected = Some(extra.saved_wallpapers.len() - 1);
            }
            *changed = true;
        }
    }

    kit::section_header(ui, "已保存壁纸");
    ui.horizontal(|ui| {
        inline_label(
            ui,
            &format!("{} 个本地资源", extra.saved_wallpapers.len()),
            11.0,
            theme::text_faint(),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if kit::small_button(ui, "own.legacy.add_a_local_wallpaper", true) {
                if let crate::filedlg::PickFile::Picked(path) =
                    crate::filedlg::FileDialog::new(crate::filedlg::PickPurpose::SavedWallpaper)
                        .set_title(crate::i18n::tr_owned("own.legacy.add_a_local_wallpaper"))
                        .add_filter(
                            crate::i18n::tr("AttachPhoto", "AttachPhoto").as_str(),
                            &["png", "jpg", "jpeg", "webp", "bmp"],
                        )
                        .add_filter(
                            crate::i18n::tr("AttachVideo", "AttachVideo").as_str(),
                            &["mp4", "m4v", "mov", "webm", "mkv"],
                        )
                        .pick_file()
                {
                    let ext = path
                        .extension()
                        .and_then(|value| value.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    let is_image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp");
                    let is_video = crate::ui::layout::backdrop::is_video_path(&path);
                    if is_image || is_video {
                        let value = path.display().to_string();
                        let index = extra
                            .saved_wallpapers
                            .iter()
                            .position(|saved| saved == &value)
                            .unwrap_or_else(|| {
                                extra.saved_wallpapers.push(value);
                                extra.saved_wallpapers.len() - 1
                            });
                        extra.saved_wallpaper_selected = Some(index);
                        if is_video {
                            settings.wallpaper_video = Some(path);
                            settings.wallpaper = Wallpaper::Video;
                        } else {
                            settings.wallpaper_image = Some(path);
                            settings.wallpaper = Wallpaper::Image;
                        }
                        *changed = true;
                    }
                }
            }
        });
    });
    ui.add_space(12.0);

    let saved = extra.saved_wallpapers.clone();
    if saved.is_empty() {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 88.0), Sense::hover());
        // rounded-xl border-dashed py-8 居中灰字
        let color = Color32::from_rgba_premultiplied(0x9a, 0xa4, 0xb1, 0x80);
        let inset = 1.0;
        let left = rect.left() + inset;
        let right = rect.right() - inset;
        let top = rect.top() + inset;
        let bottom = rect.bottom() - inset;
        let r = 12.0;
        for (a, b) in [
            (Pos2::new(left + r, top), Pos2::new(right - r, top)),
            (Pos2::new(left + r, bottom), Pos2::new(right - r, bottom)),
            (Pos2::new(left, top + r), Pos2::new(left, bottom - r)),
            (Pos2::new(right, top + r), Pos2::new(right, bottom - r)),
        ] {
            let len = (b - a).length();
            let dir = (b - a) / len.max(0.001);
            let mut t = 0.0;
            while t < len {
                let t2 = (t + 7.0).min(len);
                ui.painter()
                    .line_segment([a + dir * t, a + dir * t2], Stroke::new(2.0, color));
                t += 12.0;
            }
        }
        let g = ui.painter().layout_no_wrap(
            crate::i18n::tr_owned("own.settings.no_saved_wallpapers_yet"),
            FontId::proportional(14.0),
            theme::text_faint(),
        );
        ui.painter().galley(
            Pos2::new(
                rect.center().x - g.size().x * 0.5,
                rect.center().y - g.size().y * 0.5,
            ),
            g,
            theme::text_faint(),
        );
    } else {
        for (index, value) in saved.iter().enumerate() {
            let selected = extra.saved_wallpaper_selected == Some(index);
            let (apply, remove) = kit::card(ui, |ui| {
                let (row, response) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::click());
                if selected {
                    ui.painter().rect_filled(row, 12.0, theme::list_hover());
                }
                icons::paint(
                    ui,
                    Icon::Image,
                    Rect::from_center_size(
                        Pos2::new(row.left() + 24.0, row.center().y),
                        Vec2::splat(20.0),
                    ),
                    theme::brand(),
                );
                let path = std::path::Path::new(value);
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(value.as_str());
                widgets::text(
                    ui,
                    Pos2::new(row.left() + 44.0, row.top() + 9.0),
                    name,
                    13.0,
                    theme::text_primary(),
                );
                text_truncated(
                    ui,
                    Pos2::new(row.left() + 44.0, row.top() + 31.0),
                    value,
                    11.0,
                    theme::text_faint(),
                    (row.width() - 132.0).max(40.0),
                );
                let button_rect = Rect::from_center_size(
                    Pos2::new(row.right() - 50.0, row.center().y),
                    Vec2::new(68.0, 28.0),
                );
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(button_rect)
                        .layout(Layout::right_to_left(Align::Center)),
                );
                let remove = kit::small_button(&mut child, "RemoveWallpaperAction", false);
                (response.clicked(), remove)
            });
            if remove {
                extra.saved_wallpapers.remove(index);
                match extra.saved_wallpaper_selected {
                    Some(selected) if selected == index => {
                        extra.saved_wallpaper_selected = None;
                    }
                    Some(selected) if selected > index => {
                        extra.saved_wallpaper_selected = Some(selected - 1);
                    }
                    _ => {}
                }
                *changed = true;
            } else if apply {
                let path = std::path::PathBuf::from(value);
                if crate::ui::layout::backdrop::is_video_path(&path) {
                    settings.wallpaper_video = Some(path);
                    settings.wallpaper = Wallpaper::Video;
                } else {
                    settings.wallpaper_image = Some(path);
                    settings.wallpaper = Wallpaper::Image;
                }
                extra.saved_wallpaper_selected = Some(index);
                *changed = true;
            }
            ui.add_space(8.0);
        }
    }
    ui.add_space(24.0);

    // 深色模式下使用深色壁纸（label 卡片 + 右侧 checkbox）
    let c = kit::card(ui, |ui| {
        ui.add_space(4.0);
        let r = kit::switch_row(
            ui,
            "own.common.use_dark_wallpaper_in_dark_mode",
            Some("own.common.reloads_the_matching_installed_wallpaper_after_switching"),
            &mut extra.wallpaper_dark_mode,
        );
        ui.add_space(4.0);
        r
    });
    *changed |= c;
}
