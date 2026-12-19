//! 联系人列表。
//!
//! 顶部是「联系人 + 数量」页头；正文是一张全部联系人卡：72pt 行高 / 52pt 圆头像 /
//! 轻分隔线；音乐播放入口固定在列表下方的页脚（可见页底、底导航与渐隐带之上）。
//! 不包含搜索、字母分组、特殊入口。

use eframe::egui::{self, Align, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::data::icons::Icon;
use crate::store::models::ContactItem;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::{avatars, emoji, icons, widgets};
use crate::ui::layout::frost;
use crate::ui::pages::music_player::{self, MusicEntryStyle, MusicPlayerEvent, MusicPlayerState};

/// 卡片左右留白：与页头标题同一条视觉边线内收 10pt。
const SIDE_MARGIN: f32 = 10.0;
/// 页头内容高度（不含 Android 状态栏留白）。
const HEADER_H: f32 = 64.0;
/// 卡片圆角。
const CARD_RADIUS: u8 = 20;
/// 全部联系人行高。
const ROW_H: f32 = 72.0;
/// 列表头像直径。
const ROW_AVATAR: f32 = 52.0;
/// 卡片上下内边距。
const CARD_PAD_Y: f32 = 6.0;
/// 音乐入口与联系人列表滚动区之间的间隔。
const MUSIC_LIST_GAP: f32 = 4.0;
/// 音乐入口卡片底边到可见页底（底导航 / 手势条上方）的留白。
const MUSIC_FOOTER_GAP: f32 = 8.0;
/// 独立入口自己会在卡片上方留出的外边距（`show_entry` 的 mt-1）。
const MUSIC_ENTRY_TOP_SPACE: f32 = 4.0;

/// 联系人列表的一帧结果。
///
/// 音乐入口画在联系人列表下方，入口产生的事件
/// 也随列表一起回传，App 只负责分发。
#[derive(Default)]
pub struct ContactsOutcome {
    /// 被点击的联系人 id（None = 本帧没点行）。
    pub clicked: Option<i64>,
    /// 音乐入口产生的播放 / 右键菜单事件。
    pub music_events: Vec<MusicPlayerEvent>,
}

/// 页头之后正文的分区几何（纯函数，单测用它守住顺序与底部避让）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct ContactsBodyLayout {
    /// 联系人列表滚动区。
    list: Rect,
    /// 音乐入口宿主矩形；None = 没有当前曲目，不占位。
    music: Option<Rect>,
}

/// 把页头之后的剩余区域分成「联系人列表滚动区（上）→ 音乐入口（下）」。
///
/// `bottom_pad` 是页底需要让出的高度（悬浮底导航 / 系统手势条 / 底部渐隐带）。
/// 音乐入口的宿主矩形连 `show_entry(Standalone)` 自己的 4pt 顶距一起包住；入口卡片
/// 底边距可见页底 [`MUSIC_FOOTER_GAP`]。没有音乐时列表照旧占满整个正文区域。
fn contacts_body_layout(body: Rect, bottom_pad: f32, has_music: bool) -> ContactsBodyLayout {
    if !has_music {
        return ContactsBodyLayout {
            list: body,
            music: None,
        };
    }
    let bottom_pad = if bottom_pad.is_finite() {
        bottom_pad.max(0.0)
    } else {
        0.0
    };
    let footer_height =
        music_player::entry_height(MusicEntryStyle::Standalone) + MUSIC_ENTRY_TOP_SPACE;
    let music_bottom =
        (body.bottom() - bottom_pad - MUSIC_FOOTER_GAP).max(body.top() + footer_height);
    let music = Rect::from_min_max(
        Pos2::new(body.left(), music_bottom - footer_height),
        Pos2::new(body.right(), music_bottom),
    );
    let list_bottom = (music.top() - MUSIC_LIST_GAP).max(body.top());
    let list = Rect::from_min_max(body.min, Pos2::new(body.right(), list_bottom));
    ContactsBodyLayout {
        list,
        music: Some(music),
    }
}

/// 音乐入口页脚的底部预留：悬浮底导航（`bottom_scroll_pad` 的 overlay 部分）可见时，
/// 页底还有一层「底导航高度 + FADE_EXTRA」的渐隐带，入口若落在带里会把进度条洗淡；
/// 因此把这层渐隐带也多让出来。桌面宽屏没有底导航时只让系统手势条。
fn music_footer_reserve(ui: &Ui) -> f32 {
    let pad = crate::ui::bottom_scroll_pad(ui);
    let safe = crate::ui::bottom_safe_inset(ui.ctx(), ui.clip_rect().bottom());
    let overlay = (pad - safe).max(0.0);
    if overlay > 0.5 {
        pad + crate::ui::layout::bottom_nav::FADE_EXTRA
    } else {
        pad
    }
}

/// 左栏联系人列表：页头 → 全部联系人卡（滚动区）→ 页脚音乐入口。返回本帧结果。
pub fn contacts_list(
    ui: &mut Ui,
    contacts: &[ContactItem],
    music: Option<&mut MusicPlayerState>,
) -> ContactsOutcome {
    let mut clicked = None;
    // Android 竖屏无顶部栏：状态栏高度计入页头，页头背景 / 毛玻璃从屏幕顶边铺起；
    // 滚动内容裁剪上沿回到页头顶边，列表行可滚到状态栏后面透出（和其它页面同一口径）。
    let top_safe = crate::ui::top_safe_inset(ui.ctx());
    let header_h = HEADER_H + top_safe;

    // 页头：标题 / 数量胶囊在滚动内容与毛玻璃之后画，保持清晰。
    let (head, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), header_h), Sense::hover());
    ui.add_space(2.0);

    // 正文：联系人列表滚动区在上，音乐入口固定在列表下方（可见页底）的页脚。
    // 无当前曲目时入口不占位、列表照旧占满整页高度。
    let body = ui.available_rect_before_wrap();
    let has_current_track = music
        .as_ref()
        .is_some_and(|player| player.current().is_some());
    let bottom_pad = if has_current_track {
        music_footer_reserve(ui)
    } else {
        0.0
    };
    let layout = contacts_body_layout(body, bottom_pad, has_current_track);
    let mut music_events = Vec::new();

    // 滚动条贴到分栏线（滚动区跨过面板 4pt 内边距，行宽不变）；视口只到页脚上方。
    let mut list_host = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("contacts_list_region")
            .max_rect(layout.list)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let mut list_ui = crate::ui::scroll_ui_to_split(&mut list_host);
    let scroll_salt = "contacts_scroll";
    crate::ui::components::touch_scroll::prepare(&list_ui, scroll_salt);
    crate::ui::components::touch_scroll::vertical(scroll_salt)
        .auto_shrink([false, false])
        .show(&mut list_ui, |ui| {
            crate::ui::keep_content_width(ui);
            if top_safe > 0.5 {
                // 放开裁剪上沿到页头顶边（屏幕顶边），让列表行滚到状态栏 / 页头后面。
                let mut clip = ui.clip_rect();
                clip.min.y = clip.min.y.min(head.top());
                ui.set_clip_rect(clip);
            }
            if contacts.is_empty() {
                empty_contacts(ui);
            } else if let Some(id) = contacts_card(ui, contacts) {
                clicked = Some(id);
            }
            ui.add_space(8.0);
            ui.add_space(crate::ui::bottom_scroll_pad(ui));
        });

    // 音乐入口页脚：在列表滚动区之后绘制 / 交互（压在列表之上），不随列表滚走。
    if let (Some(player), Some(footer_rect)) = (music, layout.music) {
        let mut footer = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("contacts_music_footer")
                .max_rect(footer_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        music_events = music_player::show_entry(&mut footer, player, MusicEntryStyle::Standalone);
    }

    if top_safe > 0.5 {
        // 页头（含状态栏留白）是一整块毛玻璃：一次 pass，从屏幕顶边连续模糊到页头下沿。
        let band = Rect::from_min_max(
            Pos2::new(head.left(), head.top()),
            Pos2::new(head.right(), head.bottom()),
        );
        let mut pass = frost::BackdropPass::new(band, 0.0, 24.0);
        pass.coverage_top = 1.0;
        pass.coverage_bottom = 0.0;
        let frosted = ui
            .ctx()
            .data(|d| d.get_temp::<frost::Frost>(frost::handle_id()))
            .is_some_and(|frost| frost.frost_passes(ui, &[pass]));
        if !frosted {
            // 无毛玻璃能力时退回不透明页头底色，避免列表行与标题文字叠在一起。
            ui.painter().rect_filled(band, 0.0, theme::card_bg());
        }
    }
    header(ui, head, top_safe, contacts.len());

    ContactsOutcome {
        clicked,
        music_events,
    }
}

/// 页头：24pt 标题 + 联系人数量胶囊，不用横线切分。
fn header(ui: &Ui, head: Rect, top_safe: f32, count: usize) {
    let title = crate::i18n::tr("Contacts", "联系人");
    let title_pos = Pos2::new(head.left() + 18.0, head.top() + top_safe + 16.0);
    let galley = layout_line(
        ui,
        &title,
        theme::medium_font(24.0),
        theme::text_primary(),
        head.width() - 36.0,
    );
    let title_w = galley.size().x;
    let title_center_y = title_pos.y + galley.size().y * 0.5;
    paint_galley(ui, title_pos, &galley, theme::text_primary());

    if count == 0 {
        return;
    }
    let count_text = count.to_string();
    let count_galley = layout_line(
        ui,
        &count_text,
        theme::medium_font(12.0),
        theme::brand(),
        64.0,
    );
    let pill_w = (count_galley.size().x + 16.0).max(26.0);
    let pill = Rect::from_center_size(
        Pos2::new(
            (title_pos.x + title_w + 8.0 + pill_w * 0.5).min(head.right() - 10.0 - pill_w * 0.5),
            title_center_y,
        ),
        Vec2::new(pill_w, 22.0),
    );
    ui.painter().rect_filled(pill, 11.0, theme::brand_softer());
    paint_galley(
        ui,
        Pos2::new(
            pill.center().x - count_galley.size().x * 0.5,
            pill.center().y - count_galley.size().y * 0.5,
        ),
        &count_galley,
        theme::brand(),
    );
}

/// 全部联系人卡：一张圆角卡里排所有联系人，行内仍有完整的 hover / 点击反馈。
fn contacts_card(ui: &mut Ui, contacts: &[ContactItem]) -> Option<i64> {
    let width = ui.available_width();
    let card_w = (width - SIDE_MARGIN * 2.0).max(1.0);
    let card_h = CARD_PAD_Y * 2.0 + contacts.len() as f32 * ROW_H;
    let (slot, _) = ui.allocate_exact_size(Vec2::new(width, card_h), Sense::hover());
    let card = Rect::from_min_size(
        Pos2::new(slot.left() + SIDE_MARGIN, slot.top()),
        Vec2::new(card_w, card_h),
    );
    paint_card(
        ui,
        card,
        theme::card_bg(),
        theme::blend(theme::divider(), theme::card_bg(), 0.25),
    );

    let mut clicked = None;
    for (index, contact) in contacts.iter().enumerate() {
        let row = Rect::from_min_size(
            Pos2::new(card.left(), card.top() + CARD_PAD_Y + index as f32 * ROW_H),
            Vec2::new(card_w, ROW_H),
        );
        let resp = ui
            .interact(
                row,
                ui.scope_id().with(("contact_row", contact.id)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.hovered() {
            ui.painter().rect_filled(
                row.shrink2(Vec2::new(6.0, 3.0)),
                15.0,
                theme::blend(
                    theme::card_bg(),
                    theme::brand(),
                    if theme::is_dark() { 0.16 } else { 0.07 },
                ),
            );
        }

        // 分隔线从名字左边起，右端留出「互为联系人」胶囊的空位。
        if index + 1 < contacts.len() {
            let line = Rect::from_min_max(
                Pos2::new(row.left() + 76.0, row.bottom()),
                Pos2::new(row.right() - 14.0, row.bottom() + 1.0),
            );
            ui.painter().rect_filled(
                line,
                0.0,
                theme::blend(theme::divider(), theme::card_bg(), 0.35),
            );
        }

        let avatar = Rect::from_min_size(
            Pos2::new(row.left() + 12.0, row.top() + (ROW_H - ROW_AVATAR) * 0.5),
            Vec2::splat(ROW_AVATAR),
        );
        paint_avatar(ui, avatar, contact);

        let text_x = avatar.right() + 12.0;
        let has_mutual = contact.is_mutual_contact;
        let text_right = if has_mutual {
            row.right() - 52.0
        } else {
            row.right() - 14.0
        };
        let text_max = (text_right - text_x).max(20.0);
        let name = layout_line(
            ui,
            &contact.name,
            theme::medium_font(15.0),
            theme::text_primary(),
            text_max,
        );
        paint_galley(
            ui,
            Pos2::new(text_x, row.top() + 15.0),
            &name,
            theme::text_primary(),
        );
        let status_color = if contact.online {
            theme::badge()
        } else {
            theme::text_muted()
        };
        let status = layout_line(
            ui,
            &contact.status,
            FontId::proportional(12.5),
            status_color,
            text_max,
        );
        paint_galley(
            ui,
            Pos2::new(text_x, row.top() + 38.0),
            &status,
            status_color,
        );

        let badge_resp = if has_mutual {
            mutual_badge(ui, row, contact)
        } else {
            None
        };
        if resp.clicked() && !badge_resp.is_some_and(|resp| resp.contains_pointer()) {
            clicked = Some(contact.id);
        }
    }
    clicked
}

/// 双向联系人指示器：只有对方也把你加进通讯录时才显示。
///
/// 点击只弹「互为联系人」提示，不打开资料页。
fn mutual_badge(ui: &mut Ui, row: Rect, contact: &ContactItem) -> Option<egui::Response> {
    let center = Pos2::new(row.right() - 27.0, row.center().y);
    let badge = Rect::from_center_size(center, Vec2::splat(30.0));
    let badge_resp = ui
        .interact(
            badge,
            ui.scope_id().with(("contacts_mutual", contact.id)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if badge_resp.hovered() {
        ui.painter().rect_filled(badge, 10.0, theme::brand_soft());
    } else {
        ui.painter().rect_filled(badge, 10.0, theme::brand_softer());
    }
    icons::paint(
        ui,
        Icon::ArrowLeftRight,
        Rect::from_center_size(center, Vec2::splat(16.0)),
        if badge_resp.hovered() {
            theme::brand()
        } else {
            theme::text_faint()
        },
    );
    // 点击弹「互为联系人」提示：再点一次 / 点外部关闭。
    egui::Popup::from_toggle_button_response(&badge_resp)
        .align(egui::RectAlign::BOTTOM_END)
        .gap(6.0)
        .frame(
            egui::Frame::new()
                .fill(theme::popover_bg())
                .stroke(Stroke::new(1.0, theme::popover_border()))
                .corner_radius(10)
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::symmetric(10, 6)),
        )
        .show(|ui| {
            ui.label(
                egui::RichText::new(crate::i18n::tr_own("互为联系人"))
                    .size(12.0)
                    .color(theme::text_primary()),
            );
        });
    Some(badge_resp)
}

/// 联系人头像：注销账户走幽灵图标，其余走统一的照片 / 渐变兜底。
fn paint_avatar(ui: &Ui, rect: Rect, contact: &ContactItem) {
    if contact.deleted {
        avatars::paint_deleted(ui, rect, 100);
    } else {
        avatars::paint(
            ui,
            rect,
            &contact.name,
            contact.accent,
            contact.photo.as_ref(),
            100,
            contact.online,
            Priority::Normal,
        );
    }
}

/// 卡片底：柔和投影 + 1pt 描边 + 同圆角填充。
fn paint_card(ui: &Ui, rect: Rect, fill: Color32, stroke: Color32) {
    widgets::glass_shadow(ui, rect, CARD_RADIUS);
    ui.painter().rect(
        rect,
        CARD_RADIUS,
        fill,
        Stroke::new(1.0, stroke),
        StrokeKind::Inside,
    );
}

/// 联系人页空态：品牌浅底圆 + 图标 +「还没有联系人」文案。
fn empty_contacts(ui: &mut Ui) {
    let width = ui.available_width();
    let (slot, _) = ui.allocate_exact_size(
        Vec2::new(width, (ui.available_height() - 40.0).max(240.0)),
        Sense::hover(),
    );
    let center = Pos2::new(slot.center().x, slot.top() + 96.0);
    ui.painter()
        .circle_filled(center, 48.0, theme::brand_softer());
    ui.painter()
        .circle_stroke(center, 47.5, Stroke::new(1.0, theme::brand_soft()));
    icons::paint(
        ui,
        Icon::Contacts,
        Rect::from_center_size(center, Vec2::splat(36.0)),
        theme::brand(),
    );
    let title = crate::i18n::tr("NoContactsYet2", "在 Telegram 上还没有联系人").replace('\n', " ");
    let title = layout_line(
        ui,
        &title,
        theme::medium_font(16.0),
        theme::text_primary(),
        width - 48.0,
    );
    paint_galley(
        ui,
        Pos2::new(center.x - title.size().x * 0.5, center.y + 64.0),
        &title,
        theme::text_primary(),
    );
}

/// 右栏未选联系人时的空态：大圆图标 + 「选择联系人」。
pub fn contact_details_placeholder(ui: &mut Ui) {
    let rect = ui.max_rect();
    let center = Pos2::new(rect.center().x, rect.center().y - 8.0);
    ui.painter()
        .circle_filled(center, 58.0, theme::brand_softer());
    ui.painter()
        .circle_stroke(center, 57.5, Stroke::new(1.0, theme::brand_soft()));
    ui.painter()
        .circle_filled(center, 43.0, theme::brand_soft());
    icons::paint(
        ui,
        Icon::Contacts,
        Rect::from_center_size(center, Vec2::splat(38.0)),
        theme::brand(),
    );
    let title = crate::i18n::tr("SelectContact", "选择联系人");
    let title = layout_line(
        ui,
        &title,
        theme::medium_font(18.0),
        theme::text_primary(),
        rect.width() - 64.0,
    );
    paint_galley(
        ui,
        Pos2::new(center.x - title.size().x * 0.5, center.y + 78.0),
        &title,
        theme::text_primary(),
    );
}

/// 单行排版：截断时用省略号，保留 emoji 彩色位图。
fn layout_line(
    ui: &Ui,
    content: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        content.to_owned(),
        egui::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    // 水平对齐只用于单行居中时的亚像素基线，保留默认左对齐，调用方自己算 x。
    job.halign = Align::LEFT;
    ui.painter().layout_job(job)
}

/// 画排版结果并补 emoji 彩色字形。
fn paint_galley(ui: &Ui, pos: Pos2, galley: &std::sync::Arc<egui::Galley>, color: Color32) {
    ui.painter().galley(pos, galley.clone(), color);
    emoji::overlay_galley(ui, galley.as_ref(), pos);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> Rect {
        Rect::from_min_max(Pos2::new(12.0, 66.0), Pos2::new(372.0, 800.0))
    }

    #[test]
    fn music_entry_sits_after_contacts_list_at_the_visible_bottom() {
        let body = body();
        let layout = contacts_body_layout(body, 0.0, true);
        let music = layout.music.expect("有当前曲目时必须预留音乐入口");
        // 滚动列表在上、音乐入口在下：入口整个矩形都在列表滚动区底边之后。
        assert!(
            layout.list.bottom() <= music.top(),
            "音乐入口必须在联系人列表滚动区之后: list={:?} music={:?}",
            layout.list,
            music
        );
        assert!((music.top() - layout.list.bottom() - MUSIC_LIST_GAP).abs() < 0.01);
        // 入口宿主铺满正文宽度；卡片左右再收 STANDALONE_INSET，与联系人卡同一条边线。
        assert_eq!(music.left(), body.left());
        assert_eq!(music.right(), body.right());
        let card_left = music.left() + music_player::STANDALONE_INSET;
        let card_right = music.right() - music_player::STANDALONE_INSET;
        assert!(
            (card_left - (body.left() + SIDE_MARGIN)).abs() < 0.01,
            "卡片左边与联系人卡对齐"
        );
        assert!(
            (card_right - (body.right() - SIDE_MARGIN)).abs() < 0.01,
            "卡片右边与联系人卡对齐"
        );
        // show_entry 自己会在卡片上方留 4pt（mt-1）；卡片底边距可见页底 MUSIC_FOOTER_GAP。
        let card_top = music.top() + MUSIC_ENTRY_TOP_SPACE;
        let card_bottom = music.bottom();
        assert!(
            (card_bottom - card_top - music_player::entry_height(MusicEntryStyle::Standalone))
                .abs()
                < 0.01
        );
        assert!((card_bottom - (body.bottom() - MUSIC_FOOTER_GAP)).abs() < 0.01);
        assert!(card_top > layout.list.bottom());
    }

    #[test]
    fn music_entry_clears_bottom_navigation_and_fade_band() {
        let body = body();
        // 悬浮底导航 71 + 渐隐带 28 + 系统手势条 12（见 ui::bottom_scroll_pad / bottom_nav）。
        let bottom_pad = 71.0 + 28.0 + 12.0;
        let layout = contacts_body_layout(body, bottom_pad, true);
        let music = layout.music.expect("有曲目时必须预留音乐入口");
        assert!(
            music.bottom() <= body.bottom() - bottom_pad - MUSIC_FOOTER_GAP + 0.01,
            "音乐卡片底边必须让出底导航 / 手势条 / 渐隐带并保留页脚留白"
        );
        assert!(
            layout.list.bottom() < music.top(),
            "列表滚动区也要在页脚上方结束，内容不能钻到入口下面"
        );
        // 极端窗口高度：页脚仍留在正文顶部以下，列表被压成 0 高而不是反过来盖住入口。
        let tiny = Rect::from_min_max(Pos2::new(12.0, 66.0), Pos2::new(372.0, 80.0));
        let cramped = contacts_body_layout(tiny, bottom_pad, true);
        let cramped_music = cramped.music.expect("有曲目时必须绘制入口");
        assert!(cramped_music.top() >= tiny.top());
        assert!(cramped.list.bottom() <= cramped_music.top());
    }

    #[test]
    fn contacts_list_keeps_full_height_without_current_track() {
        let body = body();
        for pad in [0.0, 71.0 + 28.0, f32::NAN, -10.0] {
            let layout = contacts_body_layout(body, pad, false);
            assert!(layout.music.is_none(), "没有当前曲目时音乐入口不占位");
            assert_eq!(layout.list, body, "无曲目时列表滚动区保持原本的整页高度");
        }
    }
}
