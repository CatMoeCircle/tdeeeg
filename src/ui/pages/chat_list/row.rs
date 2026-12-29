//! 会话行与归档入口行：行布局、未读角标、预览行、头像绘制与空态入口。

use super::context_menu::{ChatMenuRequest, CHAT_MENU_REQUEST};
use super::metrics::{
    badge_width, galley_w, galley_w_weighted, layout_single, layout_single_weighted, paint_text,
    paint_text_weighted, unread_text, AVATAR, ROW_PAD,
};
use super::*;
use crate::settings::Settings;
use crate::store::models::{ChatItem, ChatKind, MediaKind};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::tg_icons;
use eframe::egui::{
    self, Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use std::cell::RefCell;

/// 会话行未读提示的点击类型（与搜索 / 右键菜单一样只向宿主上报动作）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatReadPrompt {
    Mentions,
    Reactions,
}

thread_local! {
    static CHAT_READ_PROMPT_REQUEST: RefCell<Option<(i64, ChatReadPrompt)>> =
        const { RefCell::new(None) };
}

/// 取走本帧会话行上「标为已读」提示的点击请求。
pub fn take_read_prompt_request() -> Option<(i64, ChatReadPrompt)> {
    CHAT_READ_PROMPT_REQUEST.with(|pending| pending.borrow_mut().take())
}

/// 会话行标题后的徽标（对齐 名称行的标识顺序）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum RowBadge {
    /// 线性图标（诈骗盾 / 静音铃）+ 颜色 + 边长。
    Icon(Icon, Color32, f32),
    /// 蓝 V 认证印章（印章 + 白勾；`text-sm` = 14）。
    Verified,
    /// 自定义 emoji 状态（TDLib custom emoji id）。
    EmojiStatus(i64),
    /// Telegram Premium 星标（只用于私聊会员）。
    Premium,
    /// 频道私信群 DIRECT 小标。
    Direct,
}

/// 一行最多挂三个徽标：主徽标（诈骗 / emoji 状态 / Premium / 蓝 V）+ DIRECT + 静音铃。
const ROW_BADGES_MAX: usize = 3;

/// 名称后的徽标集合：固定 3 格、不分配。
///
/// 每帧每个可见行都要走一遍 `row_badges`；返回 `Vec` 时滚动中每帧十几行各一次分配 +
/// 析构（列表滚动是 16ms 预算里最不能浪费的地方），这里用固定小数组装下
/// （else-if 链最多也就三个徽标）。
#[derive(Clone, Copy)]
pub(super) struct RowBadges {
    slots: [Option<RowBadge>; ROW_BADGES_MAX],
    len: usize,
}

impl RowBadges {
    fn new() -> Self {
        Self {
            slots: [None; ROW_BADGES_MAX],
            len: 0,
        }
    }

    fn push(&mut self, badge: RowBadge) {
        // 3 格是照 else-if 链定的（主徽标 + DIRECT + 静音铃）；将来要加第 4 种
        // 独立徽标必须同时改这里与 对齐的判断，别让它被静默丢掉。
        debug_assert!(
            self.len < ROW_BADGES_MAX,
            "会话行徽标超过 {ROW_BADGES_MAX} 个"
        );
        if self.len < ROW_BADGES_MAX {
            self.slots[self.len] = Some(badge);
            self.len += 1;
        }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &RowBadge> {
        self.slots[..self.len].iter().filter_map(Option::as_ref)
    }
}

// ── 归档入口行 ──────────────────────────────────────────────

/// 列表顶部的「已归档」入口（archivePosition=top / 手机下拉露出的分支）。
pub fn archive_row(ui: &mut Ui, count: i32) -> bool {
    archive_row_ex(ui, count, "", 0, false, true)
}

/// 带最近归档预览与未读数的归档入口行。`interactive=false` 用于下拉过程中的
/// 半露出预览（不响应点击），等整行露出后才允许点开。
pub fn archive_row_ex(
    ui: &mut Ui,
    _count: i32,
    preview: &str,
    unread: i32,
    plus99: bool,
    interactive: bool,
) -> bool {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, ARCHIVE_ROW_H), Sense::hover());
    let resp = ui.interact(
        rect,
        ui.scope_id().with("archive_row"),
        if interactive {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    // p-2.5 mb-1 rounded-xl → 行高 68、下间距 4。
    let body = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.bottom() - 4.0));
    if interactive && resp.hovered() {
        crate::ui::components::widgets::hover_shadow(ui, body, 12.0);
        ui.painter().rect_filled(body, 12.0, theme::list_hover());
    }

    let avatar = Rect::from_min_size(
        Pos2::new(body.left() + ROW_PAD, body.top() + ROW_PAD),
        Vec2::splat(AVATAR),
    );
    let avatar_bg = theme::blend(theme::BADGE_GRAY, theme::card_bg(), 0.28);
    ui.painter().rect_filled(avatar, AVATAR * 0.5, avatar_bg);
    let icon_rect = Rect::from_center_size(avatar.center(), Vec2::splat(24.0));
    icons::paint(
        ui,
        Icon::Archive,
        icon_rect,
        theme::contrast_text(avatar_bg),
    );

    let text_x = avatar.right() + 10.0;
    let line_top = body.top() + ROW_PAD;
    let badge_w = if unread > 0 {
        badge_width(ui, unread, plus99).max(18.0)
    } else {
        0.0
    };
    let right_reserve = if unread > 0 { badge_w + 16.0 } else { 30.0 };
    let text_max = (body.right() - ROW_PAD - text_x - right_reserve).max(20.0);
    paint_text(
        ui,
        Pos2::new(text_x, line_top),
        &crate::i18n::tr("ArchivedChats", "ArchivedChats"),
        14.0,
        theme::text_primary(),
        text_max,
    );
    // 第二行：最近一条归档会话的预览。
    paint_text(
        ui,
        Pos2::new(text_x, line_top + 23.0),
        preview,
        12.0,
        theme::text_muted(),
        text_max,
    );

    if unread > 0 {
        let badge = Rect::from_min_size(
            Pos2::new(body.right() - ROW_PAD - badge_w, line_top + 20.0),
            Vec2::new(badge_w, 18.0),
        );
        ui.painter()
            .rect_filled(badge, badge.height() * 0.5, theme::BADGE_GRAY);
        let label = unread_text(unread, plus99);
        let g = layout_single(ui, &label, 10.0, Color32::WHITE, f32::INFINITY);
        ui.painter().galley(
            Pos2::new(
                badge.center().x - g.size().x * 0.5,
                badge.center().y - g.size().y * 0.5,
            ),
            g,
            Color32::WHITE,
        );
    } else {
        let chevron = Rect::from_center_size(
            Pos2::new(body.right() - ROW_PAD - 8.0, line_top + 10.0),
            Vec2::splat(16.0),
        );
        icons::paint(ui, Icon::ChevronRight, chevron, theme::text_faint());
    }
    interactive && resp.clicked()
}

// ── 会话行 ──────────────────────────────────────────────────

// ── 头像 / 未读角标（列表行与头像栏共用）──────────────────

/// 会话行里的头像矩形：行矩形 → 48 边长、左上各 10 内边距。
///
/// 话题面板打开时左列会收成头像栏（chat_list_host::avatar_rail），头像栏的行几何
/// 必须和这里完全一致，否则列表淡出、头像栏淡入时头像会跳一下。
pub fn row_avatar_rect(row: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(row.left() + ROW_PAD, row.top() + ROW_PAD),
        Vec2::splat(AVATAR),
    )
}

/// 未读角标本体（底 + 数字），矩形由调用方给出。
///
/// 列表行放在预览行右端，头像栏放在头像右下角；尺寸 / 圆角 / 配色共用这一份，
/// 两边不会各画一个不一致的角标。
pub fn paint_unread_badge(ui: &Ui, rect: Rect, unread: i32, muted: bool, plus99: bool) {
    let color = if muted {
        theme::BADGE_GRAY
    } else {
        theme::badge()
    };
    ui.painter().rect_filled(rect, rect.height() * 0.5, color);
    let label = unread_text(unread, plus99);
    // 角标数字使用 Bold 字体面。
    let g = layout_single_weighted(
        ui,
        &label,
        10.0,
        Color32::WHITE,
        f32::INFINITY,
        theme::TextWeight::Bold,
    );
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        Color32::WHITE,
    );
}

/// 头像右下角的未读角标（头像栏用）。
///
/// margin 是角标相对头像外框的外扩量：-bottom-0.5 / -right-0.5，
/// 即向外 2pt。角标整体压在头像范围内侧，不会被 68pt 宽的头像列裁掉。
pub fn paint_avatar_unread(
    ui: &Ui,
    avatar: Rect,
    unread: i32,
    muted: bool,
    plus99: bool,
    margin: f32,
) {
    if unread <= 0 {
        return;
    }
    let width = badge_width(ui, unread, plus99).max(18.0);
    let rect = Rect::from_min_size(
        Pos2::new(
            avatar.right() + margin - width,
            avatar.bottom() + margin - 18.0,
        ),
        Vec2::new(width, 18.0),
    );
    paint_unread_badge(ui, rect, unread, muted, plus99);
}

const PROMPT_CHIP_H: f32 = 18.0;
const PROMPT_ICON: f32 = 11.0;
const PROMPT_PAD_X: f32 = 5.0;
const PROMPT_COUNT_GAP: f32 = 3.0;
const PROMPT_CHIP_GAP: f32 = 4.0;

fn prompt_chip_width(ui: &Ui, count: i32, plus99: bool) -> f32 {
    PROMPT_PAD_X * 2.0
        + PROMPT_ICON
        + PROMPT_COUNT_GAP
        + galley_w_weighted(
            ui,
            &unread_text(count, plus99),
            10.0,
            theme::TextWeight::Bold,
        )
}

fn paint_prompt_chip(
    ui: &Ui,
    rect: Rect,
    icon: Icon,
    count: i32,
    plus99: bool,
    muted: bool,
    hovered: bool,
) {
    let fill = if muted {
        if hovered {
            theme::blend(theme::BADGE_GRAY, theme::text_primary(), 0.12)
        } else {
            theme::BADGE_GRAY
        }
    } else if hovered {
        theme::brand_hover()
    } else {
        theme::badge()
    };
    ui.painter().rect_filled(rect, rect.height() * 0.5, fill);
    let icon_rect = Rect::from_center_size(
        Pos2::new(
            rect.left() + PROMPT_PAD_X + PROMPT_ICON * 0.5,
            rect.center().y,
        ),
        Vec2::splat(PROMPT_ICON),
    );
    icons::paint(ui, icon, icon_rect, Color32::WHITE);
    let label = unread_text(count, plus99);
    let g = layout_single_weighted(
        ui,
        &label,
        10.0,
        Color32::WHITE,
        f32::INFINITY,
        theme::TextWeight::Bold,
    );
    ui.painter().galley(
        Pos2::new(
            rect.left() + PROMPT_PAD_X + PROMPT_ICON + PROMPT_COUNT_GAP,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        Color32::WHITE,
    );
}

fn chat_prompt_response(
    ui: &Ui,
    rect: Rect,
    item: &ChatItem,
    prompt: ChatReadPrompt,
    label: &str,
) -> Response {
    let response = ui
        .interact(
            rect.expand(2.0),
            ui.scope_id()
                .with(("chat_row_prompt", item.id, prompt as u8)),
            Sense::click(),
        )
        .on_hover_text(label);
    crate::ui::components::touch::note_hit_target(
        ui.ctx(),
        response.id,
        response.interact_rect,
        ui.layer_id(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        CHAT_READ_PROMPT_REQUEST.with(|pending| {
            *pending.borrow_mut() = Some((item.id, prompt));
        });
    }
    response
}

/// 头像栏 / 头像右下角的 @ 与回应提示（折叠为头像栏时仍能看到）。
pub fn paint_avatar_prompts(ui: &Ui, avatar: Rect, item: &ChatItem) {
    let mut right = avatar.right() - 1.0;
    let mut paint = |icon: Icon, muted: bool| {
        let rect = Rect::from_min_size(
            Pos2::new(right - 15.0, avatar.top() - 1.0),
            Vec2::splat(15.0),
        );
        right -= 17.0;
        let fill = if muted {
            theme::BADGE_GRAY
        } else {
            theme::badge()
        };
        ui.painter().circle_filled(rect.center(), 7.5, fill);
        icons::paint(ui, icon, rect.shrink(3.0), Color32::WHITE);
    };
    if item.unread_mention_count > 0 {
        paint(Icon::AtSign, item.muted);
    }
    if item.unread_reaction_count > 0 {
        paint(Icon::Smile, item.muted);
    }
}

/// 一条完整会话行（普通模式列表项）。
///
/// `pinned` 是**当前列表**的置顶状态：TDLib 的 `is_pinned` 属于某个 chat list 的
/// 位置，分组里的置顶与主列表互不影响，所以不能直接读 `item.pinned`。
pub fn chat_row(
    ui: &mut Ui,
    item: &ChatItem,
    selected: bool,
    pinned: bool,
    settings: &Settings,
) -> Response {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::click());
    // p-2.5 mb-0.5 rounded-xl：行宽 = 列表内容宽（左右各 4 的 px-1 由左栏
    // Frame 内边距承担），行高 68 + 下间距 2。
    let body = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.bottom() - 2.0));

    if selected {
        crate::ui::components::widgets::hover_shadow(ui, body, 12.0);
        ui.painter().rect_filled(body, 12.0, theme::list_selected());
        ui.painter().rect_stroke(
            body,
            12.0,
            Stroke::new(1.0, theme::list_selected_border()),
            StrokeKind::Inside,
        );
    } else if resp.hovered() {
        crate::ui::components::widgets::hover_shadow(ui, body, 12.0);
        ui.painter().rect_filled(body, 12.0, theme::list_hover());
    }

    // 头像位置见 row_avatar_rect：话题面板打开时的头像栏也用它，保证对齐。
    let avatar = row_avatar_rect(body);
    let avatar_radius = avatar_radius_for(item, settings);
    paint_avatar(ui, avatar, item, avatar_radius);
    // 头像故事环可点：StoryRing @click.stop 打开播放器（不触发打开会话）。
    // 后登记的 interact 盖住整行，点击落在环上时行不会收到 clicked。
    if item.kind != ChatKind::Saved
        && crate::ui::components::story_ring::chat_state(item.id).is_some()
    {
        let ring_resp = ui.interact(
            avatar,
            ui.scope_id().with(("chat_row_story", item.id)),
            Sense::click(),
        );
        if ring_resp.clicked() {
            crate::ui::components::story_ring::request_open(item.id);
        }
        if ring_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }

    let content_left = avatar.right() + 10.0;
    let content_right = body.right() - ROW_PAD;
    // 标题行：text-sm（14/20）+ mb-1（4）；预览行在它下面 24 处。
    let line_top = body.top() + ROW_PAD;
    let line_center = line_top + 10.0;

    // 右上角：置顶胶囊 / 时间
    //
    // 时间串直接借用：滚动时可见行一直在换，每行每帧再 clone 一份是白给分配器
    // 与析构的活；只有没预热好时间文本时才现算一次。
    let time_owned;
    let time_text: &str = if item.time_text.is_empty() {
        time_owned = crate::ui::pages::message::chat_time_text(item.last_message_date);
        time_owned.as_str()
    } else {
        item.time_text.as_str()
    };
    // text-xs = 12/16；置顶时右侧是 px-2 py-0.5 rounded-full bg-gray-400/10
    // 胶囊（图钉 w-3.5 h-3.5 在时间左边，gap-1 = 4）。
    let time_g = layout_single(ui, time_text, 12.0, theme::text_faint(), f32::INFINITY);
    let time_w = time_g.size().x;
    let time_h = time_g.size().y;
    let right_w = if pinned {
        8.0 + 14.0 + 4.0 + time_w + 8.0
    } else {
        time_w
    };
    let right_x = content_right - right_w;
    if pinned {
        let pill = Rect::from_min_max(
            Pos2::new(right_x, line_top),
            Pos2::new(right_x + right_w, line_top + 20.0),
        );
        ui.painter().rect_filled(pill, 10.0, theme::pin_pill_bg());
        let pin = Rect::from_center_size(
            Pos2::new(pill.left() + 8.0 + 7.0, pill.center().y),
            Vec2::splat(14.0),
        );
        // Pin 旋转 45° —— Telegram 的斜向图钉。
        icons::paint_rotated(
            ui,
            Icon::Pin,
            pin,
            theme::text_faint(),
            std::f32::consts::FRAC_PI_4,
        );
        paint_text(
            ui,
            Pos2::new(
                pill.left() + 8.0 + 14.0 + 4.0,
                pill.center().y - time_h * 0.5,
            ),
            time_text,
            12.0,
            theme::pin_pill_text(),
            f32::INFINITY,
        );
    } else if !time_text.is_empty() {
        paint_text(
            ui,
            Pos2::new(right_x, line_center - time_h * 0.5),
            time_text,
            12.0,
            theme::text_faint(),
            f32::INFINITY,
        );
    }

    // 标题行：秘密聊天锁 / 机构认证 emoji / 标题 + 徽标（对齐 名称行）
    let secret = item.kind == ChatKind::Secret;
    // 名称后的徽标按 else-if 链：诈骗/虚假 → emoji 状态 → Premium → 蓝 V；
    // DIRECT 频道私信标与静音铃独立追加。
    let badges = row_badges(item);
    // DIRECT 小标是少数派（只有频道私信群才有）：文案与宽度按需算，
    // 不再每个可见行每帧都查一遍语言包 + 排一次文本。
    let (direct_label, direct_w) = if badges.iter().any(|badge| matches!(badge, RowBadge::Direct)) {
        let label = crate::i18n::tr("lng_direct_badge", "DIRECT");
        let width = galley_w(ui, &label, 9.0) + 8.0;
        (label, width)
    } else {
        (String::new(), 0.0)
    };
    let badges_w: f32 = badges
        .iter()
        .map(|badge| match badge {
            RowBadge::Icon(_, _, size) => size + 4.0,
            RowBadge::Verified => 14.0 + 4.0,
            RowBadge::EmojiStatus(_) | RowBadge::Premium => 20.0,
            RowBadge::Direct => direct_w + 4.0,
        })
        .sum();
    let mut title_x = content_left;
    if secret {
        // 名称前 13pt 锁形图标 + 4pt 间距
        let lock = Rect::from_center_size(Pos2::new(title_x + 6.5, line_center), Vec2::splat(13.0));
        icons::paint(ui, Icon::Lock, lock, theme::ONLINE_GREEN);
        title_x += 17.0;
    }
    if let Some(emoji_id) = item.verification_icon {
        // 机构认证：名称前 14pt 自定义 emoji，替代蓝 V；
        // 纹理未就绪时退回蓝 V 印章，不留空洞。
        let chip = Rect::from_center_size(Pos2::new(title_x + 7.0, line_center), Vec2::splat(14.0));
        if !crate::ui::components::emoji::paint_cached(ui, emoji_id, chip) {
            tg_icons::paint_verified(ui, chip, theme::verified_blue());
        }
        title_x += 18.0;
    }
    // 右侧时间区有 ml-1（4）。
    let title_max = (right_x - 4.0 - title_x - badges_w).max(24.0);
    let title = if item.title.is_empty() {
        "未命名会话"
    } else {
        item.title.as_str()
    };
    let title_w = paint_text_weighted(
        ui,
        Pos2::new(title_x, line_top),
        title,
        14.0,
        if secret {
            theme::ONLINE_GREEN
        } else {
            theme::text_primary()
        },
        title_max,
        // 会话名使用 Bold 字体面。
        theme::TextWeight::Bold,
    );
    let mut bx = title_x + title_w + 4.0;
    for badge in badges.iter() {
        match *badge {
            RowBadge::Icon(icon, color, size) => {
                let br = Rect::from_center_size(
                    Pos2::new(bx + size * 0.5, line_center),
                    Vec2::splat(size),
                );
                icons::paint(ui, icon, br, color);
                bx += size + 4.0;
            }
            RowBadge::Verified => {
                // 蓝 V：印章 + 白勾，名称后 gap 4（同 Icon 分支）。
                let br =
                    Rect::from_center_size(Pos2::new(bx + 7.0, line_center), Vec2::splat(14.0));
                tg_icons::paint_verified(ui, br, theme::verified_blue());
                bx += 18.0;
            }
            RowBadge::EmojiStatus(emoji_id) => {
                // 自定义 emoji 状态；
                // 纹理未就绪画灰色骨架，不拿星标冒充状态。
                let br =
                    Rect::from_center_size(Pos2::new(bx + 8.0, line_center), Vec2::splat(16.0));
                if !crate::ui::components::emoji::paint_cached(ui, emoji_id, br) {
                    ui.painter()
                        .circle_filled(br.center(), 6.0, theme::divider());
                }
                bx += 20.0;
            }
            RowBadge::Premium => {
                let br =
                    Rect::from_center_size(Pos2::new(bx + 8.0, line_center), Vec2::splat(16.0));
                crate::ui::components::tg_icons::paint(
                    ui,
                    crate::ui::components::tg_icons::TgIcon::Premium,
                    br,
                    Color32::WHITE,
                );
                bx += 20.0;
            }
            RowBadge::Direct => {
                // 频道私信群：灰色 DIRECT 小标
                let pill = Rect::from_min_size(
                    Pos2::new(bx, line_center - 8.0),
                    Vec2::new(direct_w, 16.0),
                );
                ui.painter().rect_filled(pill, 4.0, theme::pin_pill_bg());
                paint_text(
                    ui,
                    Pos2::new(pill.left() + 4.0, pill.center().y - 5.5),
                    &direct_label,
                    9.0,
                    theme::text_muted(),
                    direct_w,
                );
                bx += direct_w + 4.0;
            }
        }
    }

    // 预览行：标题行 20 + mb-1 4 之后，行高 18（右侧未读角标 h-4.5）
    // 文本是 16 行高的 text-xs，垂直居中 → 文本顶 = 34 + 1 = 35。
    let preview_y = line_top + 25.0;
    let preview_w_all = content_right - content_left;

    // 未读 @ / 回应提示固定放预览行右端，两个提示 + 消息角标一起预留正文宽度。
    let mention_w = if item.unread_mention_count > 0 {
        prompt_chip_width(ui, item.unread_mention_count, settings.unread_99_plus)
    } else {
        0.0
    };
    let reaction_w = if item.unread_reaction_count > 0 {
        prompt_chip_width(ui, item.unread_reaction_count, settings.unread_99_plus)
    } else {
        0.0
    };
    let prompts_w = if mention_w > 0.0 && reaction_w > 0.0 {
        mention_w + PROMPT_CHIP_GAP + reaction_w
    } else {
        mention_w + reaction_w
    };
    // 未读角标宽度要算两次（预览行留白 + 角标本体）：算一次共用，滚动时每行少两次量测。
    let unread_badge_w = if item.unread > 0 {
        badge_width(ui, item.unread, settings.unread_99_plus)
    } else {
        0.0
    };
    let badge_on_left = badge_on_left_for(settings, item.muted);
    let unread_right_w = if item.unread > 0 && !badge_on_left {
        unread_badge_w.max(18.0) + 8.0
    } else {
        0.0
    };
    let prompts_reserve = if prompts_w > 0.0 {
        prompts_w + 8.0
    } else {
        0.0
    };
    let preview_max = (preview_w_all - unread_right_w - prompts_reserve).max(24.0);

    // 未读角标在预览行的哪一侧（设置 → 外观 → 聊天列表 → 未读消息图标显示在左边）。
    // 「仅静音会话」打开时只对静音会话生效：非静音会话仍按默认放右侧。
    if item.unread > 0 {
        let bw = unread_badge_w.max(18.0);
        let left = if badge_on_left {
            content_left
        } else {
            content_right - bw
        };
        let brect = Rect::from_min_size(Pos2::new(left, line_top + 24.0), Vec2::new(bw, 18.0));
        // 角标本体与头像栏共用一份画法（见 paint_unread_badge）。
        paint_unread_badge(ui, brect, item.unread, item.muted, settings.unread_99_plus);
    }

    // 未读 @ / 回应提示：只读、可点，点击后由 App 调 TDLib 标为已读。
    if prompts_w > 0.0 {
        let prompts_right = if unread_right_w > 0.0 {
            content_right - unread_right_w
        } else {
            content_right
        };
        let mut x = prompts_right - prompts_w;
        let chip_rect = |left: f32, width: f32| {
            Rect::from_min_size(Pos2::new(left, preview_y), Vec2::new(width, PROMPT_CHIP_H))
        };
        if item.unread_mention_count > 0 {
            let rect = chip_rect(x, mention_w);
            let label = crate::i18n::tr("MarkAsRead", "标为已读");
            let response = chat_prompt_response(ui, rect, item, ChatReadPrompt::Mentions, &label);
            paint_prompt_chip(
                ui,
                rect,
                Icon::AtSign,
                item.unread_mention_count,
                settings.unread_99_plus,
                item.muted,
                response.hovered(),
            );
            x += mention_w + PROMPT_CHIP_GAP;
        }
        if item.unread_reaction_count > 0 {
            let rect = chip_rect(x, reaction_w);
            let label = crate::i18n::tr("MarkAsRead", "标为已读");
            let response = chat_prompt_response(ui, rect, item, ChatReadPrompt::Reactions, &label);
            paint_prompt_chip(
                ui,
                rect,
                Icon::Smile,
                item.unread_reaction_count,
                settings.unread_99_plus,
                item.muted,
                response.hovered(),
            );
        }
    }

    // 列表行没有「手动标记未读」蓝点，这里不画。

    // 角标占左侧时预览文字整体右移，避免压在角标上；右侧角标的留白已经在 preview_max 里扣掉。
    let badge_shift = if item.unread > 0 && badge_on_left {
        unread_badge_w.max(18.0) + 6.0
    } else {
        0.0
    };
    let mut x = content_left + badge_shift;
    let mut remaining = (preview_max - badge_shift).max(24.0);
    // 预览行没有「草稿：」「正在输入…」「你：」前缀，
    // 只有群组发送者名（可带迷你头像）。
    if let Some(sender) = &item.sender {
        // 群组：可选的发送者迷你头像 + 名字前缀
        if settings.show_sender_mini_avatar {
            let mini = Rect::from_min_size(Pos2::new(x, preview_y), Vec2::splat(16.0));
            let sender_deleted = crate::ui::components::avatars::is_deleted_account_name(sender);
            crate::ui::components::avatars::paint_account(
                ui,
                mini,
                sender,
                item.sender_accent.unwrap_or(item.accent),
                item.sender_photo.as_ref(),
                sender_deleted,
                settings.avatar_radius,
                false,
                crate::tdlib::queue::Priority::Low,
            );
            // gap-1.5（6）：迷你头像 16 + 6
            x += 22.0;
            remaining = (remaining - 22.0).max(20.0);
        }
        let label = format!("{sender}：");
        let w = paint_text(
            ui,
            Pos2::new(x, preview_y),
            &label,
            12.0,
            theme::text_faint(),
            remaining,
        );
        // 发送者名后 gap-1.5（6）
        x += w + 6.0;
        remaining = (remaining - w - 6.0).max(20.0);
    }
    if let Some(kind) = item.media {
        if !matches!(kind, MediaKind::Link | MediaKind::Sticker) {
            if item.last_media_spoiler || item.last_media_thumb.is_some() {
                let chip = Rect::from_min_size(Pos2::new(x, preview_y + 1.0), Vec2::splat(18.0));
                if item.last_media_spoiler {
                    let now = ui.input(|input| input.time);
                    crate::ui::components::spoiler::paint_media(
                        ui,
                        chip,
                        CornerRadius::same(2),
                        now,
                        item.last_media_thumb.as_ref(),
                        preview_spoiler_seed(item),
                    );
                } else if !crate::ui::components::avatars::paint_mini(
                    ui,
                    chip,
                    item.last_media_thumb.as_ref(),
                    10,
                ) {
                    ui.painter().rect_filled(chip, 2.0, theme::divider());
                }
                x += 23.0;
                remaining = (remaining - 23.0).max(20.0);
            } else {
                let emoji = media_emoji(kind);
                let w = paint_text(
                    ui,
                    Pos2::new(x, preview_y),
                    emoji,
                    12.0,
                    theme::text_muted(),
                    remaining,
                );
                x += w + 3.0;
                remaining = (remaining - w - 3.0).max(20.0);
            }
        }
    }
    let text = if item.last_message.is_empty() {
        media_label(item.media)
    } else {
        item.last_message.as_str()
    };
    if !text.is_empty() {
        // 预览正文是 text-gray-500（比时间/发送者的 gray-400 深一档）
        if item.last_text_spoilers.is_empty() && item.last_text_custom_emojis.is_empty() {
            paint_text(
                ui,
                Pos2::new(x, preview_y),
                text,
                12.0,
                theme::text_muted(),
                remaining,
            );
        } else {
            paint_preview_text(
                ui,
                Pos2::new(x, preview_y),
                text,
                12.0,
                theme::text_muted(),
                remaining,
                &item.last_text_spoilers,
                &item.last_text_custom_emojis,
                preview_spoiler_seed(item),
            );
        }
    }

    // 右键：只登记菜单请求（附带会话快照与指针位置），菜单由宿主下一帧渲染，
    // 这样 UI 层不需要 App / TDLib 数据。
    if let Some(position) = crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &resp) {
        CHAT_MENU_REQUEST.with(|pending| {
            *pending.borrow_mut() = Some(ChatMenuRequest {
                chat: item.clone(),
                position,
            });
        });
    }

    resp
}

fn media_emoji(media: MediaKind) -> &'static str {
    match media {
        MediaKind::Photo => "🖼",
        MediaKind::Video => "📹",
        MediaKind::Sticker => "🧩",
        MediaKind::Voice => "🎤",
        MediaKind::File => "📎",
        MediaKind::Link => "",
    }
}

fn preview_spoiler_seed(item: &ChatItem) -> u64 {
    (item.id as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ (item.last_message_id as u64).rotate_left(17)
}

/// 预览行文本：自定义 emoji 画真实贴图；spoiler 区间画成透明字形，再复用正文同一套粒子遮罩。
fn paint_preview_text(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
    spoilers: &[(usize, usize)],
    custom_emojis: &[(usize, usize, i64)],
    seed: u64,
) -> f32 {
    let mut job = egui::text::LayoutJob::default();
    if max_w.is_finite() {
        job.wrap.max_width = max_w.max(1.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('…');
    }
    let normal = egui::TextFormat {
        font_id: egui::FontId::proportional(size),
        color,
        ..Default::default()
    };
    let hidden = egui::TextFormat {
        color: Color32::TRANSPARENT,
        ..normal.clone()
    };
    let mut hidden_ranges: Vec<(usize, usize)> = spoilers
        .iter()
        .copied()
        .chain(custom_emojis.iter().map(|&(start, end, _)| (start, end)))
        .filter(|&(start, end)| {
            start < end
                && end <= text.len()
                && text.is_char_boundary(start)
                && text.is_char_boundary(end)
        })
        .collect();
    hidden_ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(hidden_ranges.len());
    for (start, end) in hidden_ranges {
        match merged.last_mut() {
            Some((_, last_end)) if start <= *last_end => *last_end = (*last_end).max(end),
            _ => merged.push((start, end)),
        }
    }
    let mut cursor = 0usize;
    for (start, end) in merged {
        if cursor < start {
            job.append(&text[cursor..start], 0.0, normal.clone());
        }
        job.append(&text[start..end], 0.0, hidden.clone());
        cursor = end;
    }
    if cursor < text.len() {
        job.append(&text[cursor..], 0.0, normal);
    }
    let galley = ui.painter().layout_job(job);
    let width = galley.size().x;
    ui.painter().galley(pos, galley.clone(), color);
    if !custom_emojis.is_empty() {
        let spans: Vec<(usize, usize, i64)> = custom_emojis
            .iter()
            .filter_map(|&(start, end, id)| {
                if id <= 0
                    || start >= end
                    || end > text.len()
                    || !text.is_char_boundary(start)
                    || !text.is_char_boundary(end)
                {
                    return None;
                }
                let from = text[..start].chars().count();
                let to = text[..end].chars().count();
                (from < to).then_some((from, to, id))
            })
            .collect();
        if !spans.is_empty() {
            crate::ui::components::emoji::paint_custom_emoji_spans(ui, pos, &galley, 0, &spans);
        }
    }
    let clip_w = if max_w.is_finite() {
        max_w.min(width)
    } else {
        width
    };
    let clip = Rect::from_min_size(pos, Vec2::new(clip_w.max(1.0), galley.size().y));
    crate::ui::components::spoiler::paint_galley_runs(
        ui,
        pos,
        &galley,
        clip,
        text,
        spoilers,
        ui.input(|input| input.time),
        crate::ui::components::spoiler::text_style(color),
        seed,
    );
    width
}

fn media_label(media: Option<MediaKind>) -> &'static str {
    match media {
        Some(MediaKind::Photo) => "[照片]",
        Some(MediaKind::Video) => "own.legacy.video",
        Some(MediaKind::Sticker) => "own.legacy.sticker",
        Some(MediaKind::Voice) => "own.legacy.voice_message",
        Some(MediaKind::File) => "own.legacy.file",
        Some(MediaKind::Link) => "[链接]",
        None => "",
    }
}

// ── 头像 ────────────────────────────────────────────────────

/// 名称后徽标的选择（217-252 的 else-if 链）。
///
/// 诈骗 / 虚假最高优先（替代其它名称后徽标）；然后 emoji 状态 → Premium → 蓝 V；
/// 频道私信 DIRECT 标与静音铃独立追加（可以同时出现在其它徽标后面）。
pub(super) fn row_badges(item: &ChatItem) -> RowBadges {
    let mut badges = RowBadges::new();
    if item.scam || item.fake {
        badges.push(RowBadge::Icon(Icon::ShieldAlert, theme::error(), 14.0));
    } else if let Some(emoji_id) = item.emoji_status.filter(|_| item.kind != ChatKind::Saved) {
        badges.push(RowBadge::EmojiStatus(emoji_id));
    } else if item.premium && item.kind != ChatKind::Saved {
        badges.push(RowBadge::Premium);
    } else if item.verified && item.verification_icon.is_none() {
        badges.push(RowBadge::Verified);
    }
    if item.is_direct_messages_group {
        badges.push(RowBadge::Direct);
    }
    if item.muted {
        badges.push(RowBadge::Icon(Icon::BellOff, theme::text_faint(), 14.0));
    }
    badges
}

/// 会话列表头像圆角。
///
/// 话题模式群组在关闭「话题模式头像跟随头像圆角」时按 25%（radius 50）画，
/// 其余情况跟随外观设置；故事环与头像共用这个值，环和头像才能同心。
/// 未读角标是否画在预览行左侧（设置 → 外观 → 聊天列表）。
///
/// 「仅静音会话」打开时只对静音会话生效：非静音会话仍按默认放右侧。
/// 判定只在这一处，绘制与单测共用同一口径。
pub(super) fn badge_on_left_for(settings: &Settings, muted: bool) -> bool {
    settings.appearance_extra.badge_on_left
        && (!settings.appearance_extra.badge_on_left_muted_only || muted)
}

pub fn avatar_radius_for(item: &ChatItem, settings: &Settings) -> u8 {
    if item.is_forum_group() && !settings.appearance_extra.forum_avatar_follows_radius {
        50
    } else {
        settings.avatar_radius
    }
}

/// 会话头像：已保存消息用蓝底书签，其他按类型/设置画首字母头像。
///
/// 有活跃故事的会话在外圈画 StoryRing：
/// 48 外径、描边 2、空隙 2，头像收进内圈；已保存消息没有环（独立分支）。
pub fn paint_avatar(ui: &Ui, rect: Rect, item: &ChatItem, radius_pct: u8) {
    if item.kind != ChatKind::Saved {
        let ring = crate::ui::components::story_ring::chat_state(item.id);
        if crate::ui::components::story_ring::paint(ui, rect, ring, radius_pct) {
            let inner = crate::ui::components::story_ring::avatar_rect(rect, rect.width());
            paint_avatar_inner(ui, inner, item, radius_pct);
            return;
        }
    }
    paint_avatar_inner(ui, rect, item, radius_pct);
}

/// 头像本体（环内 / 无环共用）。
fn paint_avatar_inner(ui: &Ui, rect: Rect, item: &ChatItem, radius_pct: u8) {
    match item.kind {
        ChatKind::Saved => {
            ui.painter().rect_filled(
                rect,
                rect.width() * radius_pct.min(100) as f32 / 100.0 * 0.5,
                theme::badge(),
            );
            let icon = Rect::from_center_size(rect.center(), Vec2::splat(rect.width() * 0.55));
            icons::paint(ui, Icon::Bookmark, icon, Color32::WHITE);
        }
        _ if item.deleted => {
            // 已注销 / 空账户（userTypeDeleted / userTypeUnknown）：
            // 画归档灰渐变 + 幽灵图标，不画「已注销账户」首字母。
            crate::ui::components::avatars::paint_deleted(ui, rect, radius_pct);
        }
        _ => {
            // 有头像照片就画照片（懒下载 + 贴图缓存），否则渐变 + 首字母
            crate::ui::components::avatars::paint(
                ui,
                rect,
                &item.title,
                item.accent,
                item.photo.as_ref(),
                radius_pct,
                // 列表行不画在线绿点。
                false,
                crate::tdlib::queue::Priority::Normal,
            );
        }
    }
}

/// 对话列表没有空态（无数据时什么都不画）；保留这个入口给
/// egui_ui 的调用点，但不再画文案/占位高度。
pub fn empty_hint(_ui: &mut Ui, _text: &str) {}
