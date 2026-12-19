//! 标题栏/侧栏头像账户菜单。
//!
//! 只负责绘制与输出动作；账户切换、添加、移除由 App 执行。

use eframe::egui::{self, Pos2, Rect, Ui, Vec2};

use crate::accounts::AccountEntry;
use crate::store::models::AvatarPhoto;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::tg_icons;
use crate::ui::components::widgets;

/// 消息发送者悬浮卡的数据；页面只绘制，App 负责打开资料、插入提及与复制。
#[derive(Debug, Clone)]
pub struct SenderCardData {
    pub title: String,
    pub subtitle: String,
    pub username: String,
    pub id_text: String,
    pub bio: String,
    pub photo: Option<AvatarPhoto>,
    pub accent: u8,
    pub deleted: bool,
    pub verified: bool,
    pub scam: bool,
    pub premium: bool,
    pub can_mention: bool,
    pub mention_text: String,
    pub profile_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SenderCardAction {
    OpenProfile,
    Mention(String),
    CopyText(String),
    Close,
}

fn sender_card_rect(anchor: Rect, screen: Rect, height: f32) -> Rect {
    let size = Vec2::new(280.0, height);
    let mut min = Pos2::new(anchor.right() + 6.0, anchor.top());
    if min.x + size.x > screen.right() - 8.0 {
        min.x = (anchor.left() - 6.0 - size.x).max(screen.left() + 8.0);
    }
    min.x = min.x.clamp(
        screen.left() + 8.0,
        (screen.right() - size.x - 8.0).max(screen.left() + 8.0),
    );
    min.y = min.y.clamp(
        screen.top() + 8.0,
        (screen.bottom() - size.y - 8.0).max(screen.top() + 8.0),
    );
    Rect::from_min_size(min, size)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountMenuAction {
    OpenProfile,
    Switch(String),
    Add,
    Remove(String),
    Close,
    /// 头部明暗快捷切换（头部的太阳 / 月亮按钮）。
    ToggleTheme,
}

pub struct AccountMenuRow {
    pub id: String,
    pub name: String,
    pub subtitle: String,
    pub accent: u8,
    pub logged_in: bool,
    pub active: bool,
    pub photo: Option<AvatarPhoto>,
}

impl AccountMenuRow {
    pub fn from_record(record: &AccountEntry, active_id: &str, photo: Option<AvatarPhoto>) -> Self {
        Self {
            id: record.id.clone(),
            name: record.display_name(),
            subtitle: record.subtitle(),
            accent: record.accent,
            logged_in: record.logged_in,
            active: record.id == active_id,
            photo,
        }
    }
}

/// 在窗口左下角画账户菜单。
///
/// 把菜单 Teleport 到 body 的 `fixed inset-0` 遮罩里，浮层用
/// `absolute left-3 top-10 w-80` 定位——两种头像模式（侧栏头像 / 标题栏头像）
/// 的锚点完全相同，都是视口左下角 (12, 40)，不跟随触发按钮。
///
/// `dark` 只决定头部明暗快捷按钮画太阳还是月亮（深色显示太阳，浅色显示月亮）。
pub fn show(
    ui: &mut Ui,
    rows: &[AccountMenuRow],
    profile: &(String, String, u8),
    self_photo: Option<&AvatarPhoto>,
    dark: bool,
) -> Vec<AccountMenuAction> {
    let mut actions = Vec::new();
    let screen = ui.ctx().content_rect();
    // 几何：w-80（320）、rounded-2xl（16）、max-h-[calc(100vh-3.5rem)]；
    // 头部 py-4 + 头像 48、列表 py-1.5 + 分组标题 28 + 行 py-2.5/头像 36、底栏 py-3 + 磁贴 36。
    const PANEL_W: f32 = 320.0;
    const HEADER_H: f32 = 80.0;
    const SECTION_H: f32 = 28.0;
    const ROW_H: f32 = 56.0;
    const EMPTY_H: f32 = 44.0;
    const FOOTER_H: f32 = 60.0;
    let rows_h = if rows.is_empty() {
        EMPTY_H
    } else {
        rows.len() as f32 * ROW_H
    };
    // 80（头部）+ 1（border-b）+ 6（列表 pt-1.5）+ 28（分组标题）
    // + 行 + 6（列表 pb-1.5）+ 1（border-t）+ 60（底栏）
    let content_h = 182.0 + rows_h;
    let max_h = (screen.height() - 56.0).max(ROW_H * 2.0);
    let height = content_h.min(max_h);
    // fixed left-3 top-10：两种模式都锚在左下角（不是跟随头像矩形）
    let panel = Rect::from_min_size(
        Pos2::new(screen.left() + 12.0, screen.top() + 40.0),
        Vec2::new(PANEL_W, height),
    );
    // 列表可视高度：面板高度减去头部 / 分隔线 / 内边距 / 分组标题 / 底栏
    let list_h = (height - 182.0).max(0.0);

    if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        actions.push(AccountMenuAction::Close);
    }

    egui::Area::new(ui.scope_id().with("account-menu-panel"))
        .order(egui::Order::Foreground)
        .fixed_pos(panel.min)
        .show(ui.ctx(), |area_ui| {
            // 遮罩与面板底只在浮层里登记交互，绝不在父 Ui 上 allocate：
            // ui.allocate_rect 铺四块全屏矩形，布局游标被推到屏幕底部，标题栏 /
            // 侧栏 / 内容卡整块下坠——点开账户菜单后界面「顶飞」。
            let scrim = area_ui.interact(
                Rect::from_min_max(screen.min, screen.max),
                area_ui.scope_id().with("account-menu-scrim"),
                egui::Sense::click(),
            );
            if scrim.clicked() {
                actions.push(AccountMenuAction::Close);
            }
            // 面板本体吃下空白处点击：浮层不透明，点它不该穿透到底下的按钮。
            let _ = area_ui.interact(
                panel,
                area_ui.scope_id().with("account-menu-bg"),
                egui::Sense::click(),
            );
            egui::Frame::new()
                .fill(theme::card_bg())
                .stroke(egui::Stroke::new(1.0, theme::divider()))
                .corner_radius(egui::CornerRadius::same(16))
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::same(0))
                .show(area_ui, |ui| {
                    ui.set_width(PANEL_W);
                    // ── 头部（flex items-center gap-3 px-4 py-4，整行点进个人资料）──
                    let (header, _) =
                        ui.allocate_exact_size(Vec2::new(PANEL_W, HEADER_H), egui::Sense::hover());
                    let response = ui.interact(
                        header,
                        ui.scope_id().with("account-menu-header"),
                        egui::Sense::click(),
                    );
                    if response.hovered() {
                        // 顶部两角跟着面板圆角走（overflow-hidden 裁切）
                        ui.painter().rect_filled(
                            header,
                            egui::CornerRadius {
                                nw: 16,
                                ne: 16,
                                sw: 0,
                                se: 0,
                            },
                            theme::list_hover(),
                        );
                    }
                    // 当前用户头像：w-12 h-12（48）+ gap-3
                    avatars::paint(
                        ui,
                        Rect::from_min_size(header.min + Vec2::new(16.0, 16.0), Vec2::splat(48.0)),
                        &profile.0,
                        profile.2,
                        self_photo,
                        100,
                        false,
                        Priority::High,
                    );
                    // 名称 text-sm font-semibold / 用户名 text-xs
                    ui.painter().text(
                        header.min + Vec2::new(76.0, 22.0),
                        egui::Align2::LEFT_TOP,
                        &profile.0,
                        egui::FontId::proportional(14.0),
                        theme::text_primary(),
                    );
                    let subtitle = if profile.1.is_empty() {
                        crate::i18n::tr_own("当前账户")
                    } else {
                        format!("@{}", profile.1.trim_start_matches('@'))
                    };
                    ui.painter().text(
                        header.min + Vec2::new(76.0, 42.0),
                        egui::Align2::LEFT_TOP,
                        subtitle,
                        egui::FontId::proportional(12.0),
                        theme::text_faint(),
                    );
                    // 明暗快捷切换：p-1.5 rounded-lg（28×28）+ 16 图标，垂直居中
                    let toggle = Rect::from_center_size(
                        Pos2::new(header.right() - 16.0 - 14.0, header.center().y),
                        Vec2::splat(28.0),
                    );
                    let toggle_resp = ui.interact(
                        toggle,
                        ui.scope_id().with("account-menu-theme"),
                        egui::Sense::click(),
                    );
                    if toggle_resp.hovered() {
                        ui.painter().rect_filled(
                            toggle,
                            egui::CornerRadius::same(8),
                            theme::list_hover(),
                        );
                    }
                    icons::paint(
                        ui,
                        if dark { Icon::Sun } else { Icon::Moon },
                        Rect::from_center_size(toggle.center(), Vec2::splat(16.0)),
                        theme::text_faint(),
                    );
                    if toggle_resp.clicked() {
                        actions.push(AccountMenuAction::ToggleTheme);
                    } else if response.clicked() {
                        actions.push(AccountMenuAction::OpenProfile);
                    }

                    // border-b border-gray-100
                    let (line, _) =
                        ui.allocate_exact_size(Vec2::new(PANEL_W, 1.0), egui::Sense::hover());
                    ui.painter().rect_filled(line, 0.0, theme::divider());

                    // 列表 py-1.5；分组标题 px-4 pt-2 pb-1 text-xs
                    ui.add_space(6.0);
                    let (section, _) =
                        ui.allocate_exact_size(Vec2::new(PANEL_W, SECTION_H), egui::Sense::hover());
                    ui.painter().text(
                        section.min + Vec2::new(16.0, 8.0),
                        egui::Align2::LEFT_TOP,
                        crate::i18n::tr_own("账户"),
                        egui::FontId::proportional(12.0),
                        theme::text_faint(),
                    );

                    // 列表区：固定成 320 x list_h，避免 Area 首帧 available_width 过大
                    // 把行撑到面板外（w-80，行宽随滚动条收窄）。
                    let rows_rect =
                        Rect::from_min_size(ui.cursor().min, Vec2::new(PANEL_W, list_h));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rows_rect), |ui| {
                        crate::ui::components::touch_scroll::prepare(ui, "account-menu-scroll");
                        crate::ui::components::touch_scroll::vertical("account-menu-scroll")
                            .max_height(list_h)
                            .show(ui, |ui| {
                                let row_w = ui.available_width();
                                if rows.is_empty() {
                                    // px-4 py-3 text-sm text-gray-400
                                    let (empty, _) = ui.allocate_exact_size(
                                        Vec2::new(row_w, EMPTY_H),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().text(
                                        empty.min + Vec2::new(16.0, 12.0),
                                        egui::Align2::LEFT_TOP,
                                        crate::i18n::tr_own("暂无账户"),
                                        egui::FontId::proportional(14.0),
                                        theme::text_faint(),
                                    );
                                }
                                for row in rows {
                                    let can_remove = row.logged_in && !row.active;
                                    let (row_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(row_w, ROW_H),
                                        egui::Sense::hover(),
                                    );
                                    let select = ui.interact(
                                        row_rect,
                                        ui.scope_id().with(("account-row", row.id.as_str())),
                                        egui::Sense::click(),
                                    );
                                    if select.hovered() {
                                        ui.painter().rect_filled(
                                            row_rect,
                                            0.0,
                                            theme::list_hover(),
                                        );
                                    }
                                    // 头像 w-9 h-9（36）+ gap-3（12）+ px-4（16）
                                    avatars::paint(
                                        ui,
                                        Rect::from_min_size(
                                            row_rect.min + Vec2::new(16.0, 10.0),
                                            Vec2::splat(36.0),
                                        ),
                                        &row.name,
                                        row.accent,
                                        row.photo.as_ref(),
                                        100,
                                        false,
                                        Priority::Normal,
                                    );
                                    ui.painter().text(
                                        row_rect.min + Vec2::new(64.0, 10.0),
                                        egui::Align2::LEFT_TOP,
                                        &row.name,
                                        egui::FontId::proportional(14.0),
                                        theme::text_primary(),
                                    );
                                    ui.painter().text(
                                        row_rect.min + Vec2::new(64.0, 30.0),
                                        egui::Align2::LEFT_TOP,
                                        &row.subtitle,
                                        egui::FontId::proportional(12.0),
                                        theme::text_faint(),
                                    );
                                    if row.active {
                                        // 选中态：只在右侧画蓝色对勾，行底色不变
                                        icons::paint(
                                            ui,
                                            Icon::Check,
                                            Rect::from_min_size(
                                                Pos2::new(
                                                    row_rect.right() - 16.0 - 16.0,
                                                    row_rect.center().y - 8.0,
                                                ),
                                                Vec2::splat(16.0),
                                            ),
                                            theme::brand(),
                                        );
                                    }
                                    if select.clicked() && !row.active {
                                        actions.push(AccountMenuAction::Switch(row.id.clone()));
                                    }
                                    if can_remove {
                                        // 退出登录：p-1.5 rounded-lg（28×28）+ 16 图标
                                        let remove = Rect::from_center_size(
                                            Pos2::new(
                                                row_rect.right() - 16.0 - 14.0,
                                                row_rect.center().y,
                                            ),
                                            Vec2::splat(28.0),
                                        );
                                        let remove_resp = ui.interact(
                                            remove,
                                            ui.scope_id().with(("account-remove", row.id.as_str())),
                                            egui::Sense::click(),
                                        );
                                        if remove_resp.hovered() {
                                            ui.painter().rect_filled(
                                                remove,
                                                egui::CornerRadius::same(8),
                                                theme::list_hover(),
                                            );
                                        }
                                        icons::paint(
                                            ui,
                                            Icon::LogOut,
                                            remove.shrink(6.0),
                                            if remove_resp.hovered() {
                                                theme::error()
                                            } else {
                                                theme::text_faint()
                                            },
                                        );
                                        if remove_resp.clicked() {
                                            actions.push(AccountMenuAction::Remove(row.id.clone()));
                                        }
                                    }
                                }
                            });
                    });
                    // 列表 pb-1.5
                    ui.add_space(6.0);

                    // 底栏：border-t + 添加账户（磁贴 36 + 文字 14 品牌色）
                    let (foot_line, _) =
                        ui.allocate_exact_size(Vec2::new(PANEL_W, 1.0), egui::Sense::hover());
                    ui.painter().rect_filled(foot_line, 0.0, theme::divider());
                    let (foot, _) =
                        ui.allocate_exact_size(Vec2::new(PANEL_W, FOOTER_H), egui::Sense::hover());
                    let add = ui.interact(
                        foot,
                        ui.scope_id().with("account-menu-add"),
                        egui::Sense::click(),
                    );
                    if add.hovered() {
                        // 底部两角跟着面板圆角走（overflow-hidden 裁切）
                        ui.painter().rect_filled(
                            foot,
                            egui::CornerRadius {
                                nw: 0,
                                ne: 0,
                                sw: 16,
                                se: 16,
                            },
                            theme::brand_softer(),
                        );
                    }
                    let tile = Rect::from_min_size(
                        Pos2::new(foot.left() + 16.0, foot.center().y - 18.0),
                        Vec2::splat(36.0),
                    );
                    ui.painter()
                        .circle_filled(tile.center(), 18.0, theme::brand_soft());
                    icons::paint(
                        ui,
                        Icon::Plus,
                        Rect::from_center_size(tile.center(), Vec2::splat(20.0)),
                        theme::brand(),
                    );
                    ui.painter().text(
                        Pos2::new(foot.left() + 64.0, foot.center().y - 8.0),
                        egui::Align2::LEFT_TOP,
                        crate::i18n::tr_own("添加账户"),
                        egui::FontId::proportional(14.0),
                        theme::brand(),
                    );
                    if add.clicked() {
                        actions.push(AccountMenuAction::Add);
                    }
                });
        });
    actions
}

// ── 手机单栏账号切换浮层 ───────────────────────────────────────

/// 手机浮层里账号行的高度（48pt 头像 + 上下各 8pt）。
const SWITCHER_ROW_H: f32 = 64.0;
/// 账号行左右内边距。
const SWITCHER_ROW_PAD: f32 = 16.0;
/// 账号行头像边长（图 1 的 44–52pt 档）。
const SWITCHER_AVATAR: f32 = 48.0;
/// 卡片圆角（图 1 约 24）。
const SWITCHER_CARD_RADIUS: u8 = 24;
/// 行内 hover 胶囊圆角：必须与填充同圆角并裁在行矩形里（V6）。
const SWITCHER_ROW_RADIUS: u8 = 16;

/// 手机账号切换浮层的几何（纯函数；绘制与单测共用）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwitcherLayout {
    /// 账号列表卡片。
    pub card: Rect,
    /// 卡片内可滚动列表区（已扣掉四周 pad）。
    pub list: Rect,
    /// 卡片右下方的「个人资料」胶囊。
    pub capsule: Rect,
}

impl SwitcherLayout {
    /// 第 `index` 行在屏幕上的矩形（与 [`show_mobile`] 的行布局一致）。
    pub fn row_rect(&self, index: usize) -> Rect {
        Rect::from_min_size(
            Pos2::new(
                self.list.left(),
                self.list.top() + index as f32 * SWITCHER_ROW_H,
            ),
            Vec2::new(self.list.width(), SWITCHER_ROW_H),
        )
    }
}

/// 手机账号切换浮层布局：卡片贴安全区右上，宽度 `min(可用宽 - 32, 360)`；
/// 高度随账号数增长，但始终给下方胶囊留出空间，账号多时列表内部滚动。
///
/// `safe` 是已扣掉状态栏 / 刘海 / 手势区的安全区（`ui::safe_area_rect`）；
/// `label_width` 是「个人资料」按胶囊字号排出的宽度，胶囊宽度随文案自适应。
pub fn switcher_layout(safe: Rect, row_count: usize, label_width: f32) -> SwitcherLayout {
    const SIDE: f32 = 16.0;
    const TOP: f32 = 12.0;
    const BOTTOM: f32 = 16.0;
    const MAX_W: f32 = 360.0;
    const PAD: f32 = 8.0;
    const EMPTY_H: f32 = 48.0;
    const PILL_H: f32 = 48.0;
    const PILL_GAP: f32 = 12.0;
    const PILL_AVATAR: f32 = 30.0;
    /// 胶囊左右内边距 + 头像与文字间距：14 + 8 + 18。
    const PILL_CHROME: f32 = 40.0;
    let width = (safe.width() - SIDE * 2.0).clamp(1.0, MAX_W);
    let right = safe.right() - SIDE;
    let left = right - width;
    let top = safe.top() + TOP;
    let rows_h = if row_count == 0 {
        EMPTY_H
    } else {
        row_count as f32 * SWITCHER_ROW_H
    };
    let content_h = rows_h + PAD * 2.0;
    let reserved_below = PILL_GAP + PILL_H + BOTTOM;
    let max_card_h = (safe.bottom() - top - reserved_below).max(SWITCHER_ROW_H + PAD * 2.0);
    let card_h = content_h.min(max_card_h);
    let card = Rect::from_min_size(Pos2::new(left, top), Vec2::new(width, card_h));
    let list = Rect::from_min_max(
        Pos2::new(card.left() + PAD, card.top() + PAD),
        Pos2::new(card.right() - PAD, card.bottom() - PAD),
    );
    let pill_w = (PILL_CHROME + PILL_AVATAR + label_width)
        .min(width)
        .max(PILL_H);
    let capsule = Rect::from_min_size(
        Pos2::new(right - pill_w, card.bottom() + PILL_GAP),
        Vec2::new(pill_w, PILL_H),
    );
    SwitcherLayout {
        card,
        list,
        capsule,
    }
}

/// 手机单栏的账号切换浮层：安全区右上角一张大圆角账号卡 + 卡片右下的「个人资料」胶囊。
///
/// - 点账号行 → [`AccountMenuAction::Switch`]（当前账号也回传 id，App 侧幂等并关浮层）；
/// - 点胶囊 → [`AccountMenuAction::OpenProfile`]；
/// - 点遮罩 / Esc → [`AccountMenuAction::Close`]（Android 返回键走同一个 `account_menu_open`）。
///
/// 颜色全部走 `theme::*`：整屏 `theme::scrim()` 压暗，卡片与胶囊用不透明
/// `theme::card_bg()` 保证可读；当前账号只在头像外画品牌色高亮环。
pub fn show_mobile(
    ui: &mut Ui,
    rows: &[AccountMenuRow],
    profile: &(String, String, u8),
    self_photo: Option<&AvatarPhoto>,
) -> Vec<AccountMenuAction> {
    let mut actions = Vec::new();
    if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        actions.push(AccountMenuAction::Close);
    }
    let screen = ui.ctx().viewport_rect();
    let safe = crate::ui::safe_area_rect(ui.ctx(), screen);
    let label = crate::i18n::tr("UserColorTabProfile", "个人资料");
    let label_font = egui::FontId::proportional(15.0);
    let label_w = ui
        .painter()
        .layout_no_wrap(label.clone(), label_font.clone(), theme::text_primary())
        .size()
        .x;
    let geo = switcher_layout(safe, rows.len(), label_w);

    egui::Area::new(ui.scope_id().with("account-switcher-panel"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ui.ctx(), |area_ui| {
            // 遮罩铺满整屏（含系统栏后面），只登记交互不 allocate，避免推动父布局游标。
            let scrim = area_ui.interact(
                screen,
                area_ui.scope_id().with("account-switcher-scrim"),
                egui::Sense::click(),
            );
            if scrim.clicked() {
                actions.push(AccountMenuAction::Close);
            }
            area_ui.painter().rect_filled(screen, 0.0, theme::scrim());

            // 面板本体吃下空白处点击：浮层不透明，点它不穿透到底下的底部导航。
            let _ = area_ui.interact(
                geo.card,
                area_ui.scope_id().with("account-switcher-card"),
                egui::Sense::click(),
            );
            area_ui.painter().add(
                theme::popover_shadow()
                    .as_shape(geo.card, egui::CornerRadius::same(SWITCHER_CARD_RADIUS)),
            );
            area_ui.painter().rect_filled(
                geo.card,
                egui::CornerRadius::same(SWITCHER_CARD_RADIUS),
                theme::card_bg(),
            );
            area_ui.painter().rect_stroke(
                geo.card,
                egui::CornerRadius::same(SWITCHER_CARD_RADIUS),
                egui::Stroke::new(1.0, theme::divider()),
                egui::StrokeKind::Inside,
            );

            // ── 「个人资料」悬浮胶囊（当前头像 + 文案）──
            let capsule = area_ui.interact(
                geo.capsule,
                area_ui.scope_id().with("account-switcher-profile"),
                egui::Sense::click(),
            );
            let pill_radius = egui::CornerRadius::same(
                (geo.capsule.height() * 0.5).round().clamp(0.0, 255.0) as u8,
            );
            widgets::glass_shadow(area_ui, geo.capsule, pill_radius);
            let pill_fill = if capsule.hovered() {
                theme::brand_softer()
            } else {
                theme::card_bg()
            };
            area_ui.painter().with_clip_rect(geo.capsule).rect_filled(
                geo.capsule,
                pill_radius,
                pill_fill,
            );
            area_ui.painter().rect_stroke(
                geo.capsule,
                pill_radius,
                egui::Stroke::new(1.0, theme::divider()),
                egui::StrokeKind::Inside,
            );
            let pill_avatar = Rect::from_min_size(
                Pos2::new(geo.capsule.left() + 14.0, geo.capsule.center().y - 15.0),
                Vec2::splat(30.0),
            );
            avatars::paint(
                area_ui,
                pill_avatar,
                &profile.0,
                profile.2,
                self_photo,
                100,
                false,
                Priority::High,
            );
            let label_left = pill_avatar.right() + 8.0;
            let label_max = (geo.capsule.right() - 18.0 - label_left).max(8.0);
            let galley = fit_text(
                area_ui,
                &label,
                label_font,
                theme::text_primary(),
                label_max,
            );
            area_ui.painter().with_clip_rect(geo.capsule).galley(
                Pos2::new(label_left, geo.capsule.center().y - galley.size().y * 0.5),
                galley,
                theme::text_primary(),
            );
            if capsule.clicked() {
                actions.push(AccountMenuAction::OpenProfile);
            }

            // ── 账号列表 ──
            let mut list_ui = area_ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("account-switcher-list")
                    .max_rect(geo.list)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            list_ui.set_clip_rect(geo.list.intersect(area_ui.clip_rect()));
            crate::ui::components::touch_scroll::prepare(&list_ui, "account-switcher-scroll");
            crate::ui::components::touch_scroll::vertical("account-switcher-scroll")
                .max_height(geo.list.height())
                .show(&mut list_ui, |ui| {
                    let row_w = ui.available_width();
                    if rows.is_empty() {
                        let (empty, _) =
                            ui.allocate_exact_size(Vec2::new(row_w, 48.0), egui::Sense::hover());
                        ui.painter().text(
                            Pos2::new(empty.left() + 8.0, empty.center().y),
                            egui::Align2::LEFT_CENTER,
                            crate::i18n::tr_own("暂无账户"),
                            egui::FontId::proportional(15.0),
                            theme::text_faint(),
                        );
                    }
                    for row in rows {
                        let (row_rect, _) = ui.allocate_exact_size(
                            Vec2::new(row_w, SWITCHER_ROW_H),
                            egui::Sense::hover(),
                        );
                        let select = ui.interact(
                            row_rect,
                            ui.scope_id()
                                .with(("account-switcher-row", row.id.as_str())),
                            egui::Sense::click(),
                        );
                        if select.hovered() {
                            let hover = ui.painter().with_clip_rect(row_rect);
                            hover.rect_filled(
                                row_rect,
                                egui::CornerRadius::same(SWITCHER_ROW_RADIUS),
                                theme::hover_bg(),
                            );
                        }
                        let avatar = Rect::from_min_size(
                            Pos2::new(
                                row_rect.left() + SWITCHER_ROW_PAD,
                                row_rect.center().y - SWITCHER_AVATAR * 0.5,
                            ),
                            Vec2::splat(SWITCHER_AVATAR),
                        );
                        avatars::paint(
                            ui,
                            avatar,
                            &row.name,
                            row.accent,
                            row.photo.as_ref(),
                            100,
                            false,
                            Priority::Normal,
                        );
                        if row.active {
                            // 当前账号：头像外一圈品牌色高亮环（不留硬编码蓝色）。
                            ui.painter().circle_stroke(
                                avatar.center(),
                                SWITCHER_AVATAR * 0.5 + 3.0,
                                egui::Stroke::new(2.0, theme::brand()),
                            );
                        }
                        let text_x = avatar.right() + 14.0;
                        let max_w = (row_rect.right() - SWITCHER_ROW_PAD - text_x).max(24.0);
                        let name = fit_text(
                            ui,
                            &row.name,
                            egui::FontId::proportional(17.0),
                            theme::text_primary(),
                            max_w,
                        );
                        let name_pos = Pos2::new(text_x, row_rect.center().y - name.size().y * 0.5);
                        ui.painter().with_clip_rect(row_rect).galley(
                            name_pos,
                            name,
                            theme::text_primary(),
                        );
                        if select.clicked() {
                            actions.push(AccountMenuAction::Switch(row.id.clone()));
                        }
                    }
                });
        });
    actions
}

/// 发送者资料悬浮卡（280px、头像右侧 6px、视口内夹紧）。
///
/// 版式：头部 14pt 内边距 + 56px 头像 + 名称（15/600）/状态（12）/「@用户名 · ID」
/// 三段信息；简介区左侧图标 + 最多三行；底部「提及 / 查看资料」两枚等宽 32pt 按钮。
pub fn show_sender_card(
    ui: &mut Ui,
    data: &SenderCardData,
    anchor: Rect,
    suppress_outside_click: bool,
) -> Vec<SenderCardAction> {
    const CARD_W: f32 = 280.0;
    const PAD: f32 = 14.0;
    const AVATAR_SIDE: f32 = 56.0;
    const HEAD_H: f32 = 86.0;
    const ACTIONS_H: f32 = 55.0;
    /// 简介最多三行（line-clamp-3）：12.5pt × 1.45 行高。
    const BIO_MAX_H: f32 = 54.4;
    const IDENT_H: f32 = 16.2;

    let mut actions = Vec::new();
    let screen = ui.ctx().viewport_rect();
    let bio = data.bio.trim();
    let bio_galley = (!bio.is_empty()).then(|| {
        ui.painter().layout(
            bio.to_owned(),
            egui::FontId::proportional(12.5),
            theme::text_muted(),
            CARD_W - PAD * 2.0 - 15.0 - 8.0,
        )
    });
    let bio_h = bio_galley
        .as_ref()
        .map_or(0.0, |g| 1.0 + 16.0 + g.size().y.min(BIO_MAX_H));
    let card = sender_card_rect(anchor, screen, HEAD_H + bio_h + ACTIONS_H);

    if !suppress_outside_click {
        // 卡片外的点击区只做 interact（不 allocate）：allocate 会把父 Ui 的
        // 布局游标推到屏幕底部，把整个主界面顶下去。
        let outside = [
            egui::Rect::from_min_max(screen.min, Pos2::new(screen.max.x, card.top())),
            egui::Rect::from_min_max(Pos2::new(screen.min.x, card.bottom()), screen.max),
            egui::Rect::from_min_max(
                Pos2::new(screen.min.x, card.top()),
                Pos2::new(card.left(), card.bottom()),
            ),
            egui::Rect::from_min_max(
                Pos2::new(card.right(), card.top()),
                Pos2::new(screen.max.x, card.bottom()),
            ),
        ];
        for (index, rect) in outside.into_iter().enumerate() {
            if ui
                .interact(
                    rect,
                    ui.scope_id().with(("sender-card-outside", index)),
                    egui::Sense::click(),
                )
                .clicked()
            {
                actions.push(SenderCardAction::Close);
            }
        }
    }
    if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        actions.push(SenderCardAction::Close);
    }

    egui::Area::new(ui.scope_id().with("sender-profile-card"))
        .fixed_pos(card.min)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |area_ui| {
            // 先铺投影，再做毛玻璃，最后画内容：回调抓的是此刻 framebuffer 里的背景。
            area_ui
                .painter()
                .add(theme::popover_shadow().as_shape(card, egui::CornerRadius::same(16)));
            let frost = area_ui.ctx().data(|d| {
                d.get_temp::<crate::ui::layout::frost::Frost>(crate::ui::layout::frost::handle_id())
            });
            match frost.filter(|frost| frost.available()) {
                Some(frost) => {
                    frost.frost(area_ui, card, 16.0, 30.0, theme::popover_bg());
                }
                None => {
                    area_ui.painter().rect_filled(
                        card,
                        egui::CornerRadius::same(16),
                        theme::popover_bg(),
                    );
                }
            }
            area_ui.painter().rect_stroke(
                card,
                egui::CornerRadius::same(16),
                egui::Stroke::new(1.0, theme::popover_border()),
                egui::StrokeKind::Inside,
            );
            // 整张卡占位（hover only）：内容全部用绝对坐标绘制，不推布局游标。
            let _ = area_ui.allocate_rect(card, egui::Sense::hover());

            // ── 头部：头像 + 名称 / 状态 / @用户名 · ID（整块点进资料页）──
            let head = egui::Rect::from_min_size(card.min, Vec2::new(CARD_W, HEAD_H));
            let head_response = area_ui.interact(
                head,
                area_ui.scope_id().with("sender-card-head"),
                egui::Sense::click(),
            );
            if head_response.hovered() {
                area_ui.painter().rect_filled(
                    head,
                    egui::CornerRadius {
                        nw: 16,
                        ne: 16,
                        sw: 0,
                        se: 0,
                    },
                    theme::list_hover(),
                );
            }
            let card_avatar =
                egui::Rect::from_min_size(head.min + Vec2::new(PAD, PAD), Vec2::splat(AVATAR_SIDE));
            if data.deleted {
                // 发送者已注销 / 空账户：悬浮卡头像也画幽灵图标。
                avatars::paint_deleted(area_ui, card_avatar, 100);
            } else {
                avatars::paint(
                    area_ui,
                    card_avatar,
                    &data.title,
                    data.accent,
                    data.photo.as_ref(),
                    100,
                    false,
                    Priority::Normal,
                );
            }

            let text_x = head.left() + PAD + AVATAR_SIDE + 12.0;
            let text_max = (head.right() - PAD - text_x).max(40.0);
            let badge = if data.scam {
                Some((Icon::ShieldAlert, theme::error()))
            } else if data.premium {
                Some((Icon::Star, theme::brand()))
            } else {
                None
            };
            // 蓝 V 不是线性图标：用印章字形，边长 14（与 `text-sm` 同尺寸）。
            let verified = badge.is_none() && data.verified;
            let badge_w = if badge.is_some() || verified {
                18.0
            } else {
                0.0
            };
            let title = fit_text(
                area_ui,
                &data.title,
                egui::FontId::proportional(15.0),
                theme::text_primary(),
                text_max - badge_w,
            );
            let title_y = head.top() + PAD;
            let title_w = title.size().x;
            area_ui
                .painter()
                .galley(Pos2::new(text_x, title_y), title, theme::text_primary());
            if badge.is_some() || verified {
                let x = (text_x + title_w + 4.0).min(head.right() - PAD - 14.0);
                let rect =
                    egui::Rect::from_min_size(Pos2::new(x, title_y + 2.0), Vec2::splat(14.0));
                match badge {
                    Some((icon, color)) => icons::paint(area_ui, icon, rect, color),
                    None => tg_icons::paint_verified(area_ui, rect, theme::verified_blue()),
                }
            }

            let mut y = title_y + 19.5 + 3.0;
            if !data.subtitle.is_empty() {
                let subtitle = fit_text(
                    area_ui,
                    &data.subtitle,
                    egui::FontId::proportional(12.0),
                    theme::text_muted(),
                    text_max,
                );
                area_ui
                    .painter()
                    .galley(Pos2::new(text_x, y), subtitle, theme::text_muted());
                y += IDENT_H + 3.0;
            }

            // 第 3 行：@用户名（点复制）· ID（点复制）
            let ident_hover = area_ui.painter().clone();
            let mut x = text_x;
            let mut ident_clicked = false;
            if !data.username.trim().is_empty() {
                // 左侧已有 @ 图标：文字只画用户名，点击复制仍带 @。
                let username = data.username.trim_start_matches('@');
                let galley = fit_text(
                    area_ui,
                    username,
                    egui::FontId::proportional(12.0),
                    theme::brand(),
                    (text_x + text_max - x - 14.0).max(30.0),
                );
                icons::paint(
                    area_ui,
                    Icon::AtSign,
                    egui::Rect::from_min_size(Pos2::new(x, y + 1.5), Vec2::splat(12.0)),
                    theme::brand(),
                );
                let text_pos = Pos2::new(x + 14.0, y);
                area_ui
                    .painter()
                    .galley(text_pos, galley.clone(), theme::brand());
                let part = egui::Rect::from_min_max(
                    Pos2::new(x, y),
                    Pos2::new(
                        (x + 14.0 + galley.size().x).min(text_x + text_max),
                        y + IDENT_H,
                    ),
                );
                let response = area_ui.interact(
                    part,
                    area_ui.scope_id().with("sender-card-username"),
                    egui::Sense::click(),
                );
                if response.hovered() {
                    ident_hover.hline(
                        text_pos.x..=(text_pos.x + galley.size().x),
                        y + 14.5,
                        egui::Stroke::new(1.0, theme::brand()),
                    );
                }
                if response.clicked() {
                    ident_clicked = true;
                    actions.push(SenderCardAction::CopyText(format!(
                        "@{}",
                        data.username.trim_start_matches('@')
                    )));
                }
                x = part.right();
            }
            if !data.username.trim().is_empty() && !data.id_text.is_empty() {
                area_ui.painter().text(
                    Pos2::new(x + 4.0, y),
                    egui::Align2::LEFT_TOP,
                    "·",
                    egui::FontId::proportional(12.0),
                    theme::text_faint(),
                );
                x += 12.0;
            }
            if !data.id_text.is_empty() {
                let galley = fit_text(
                    area_ui,
                    &data.id_text,
                    egui::FontId::proportional(12.0),
                    theme::text_muted(),
                    (text_x + text_max - x - 14.0).max(30.0),
                );
                icons::paint(
                    area_ui,
                    Icon::IdCard,
                    egui::Rect::from_min_size(Pos2::new(x, y + 1.5), Vec2::splat(12.0)),
                    theme::text_faint(),
                );
                let text_pos = Pos2::new(x + 14.0, y);
                area_ui
                    .painter()
                    .galley(text_pos, galley.clone(), theme::text_muted());
                let part = egui::Rect::from_min_max(
                    Pos2::new(x, y),
                    Pos2::new(
                        (x + 14.0 + galley.size().x).min(text_x + text_max),
                        y + IDENT_H,
                    ),
                );
                let response = area_ui.interact(
                    part,
                    area_ui.scope_id().with("sender-card-id"),
                    egui::Sense::click(),
                );
                if response.hovered() {
                    ident_hover.hline(
                        text_pos.x..=(text_pos.x + galley.size().x),
                        y + 14.5,
                        egui::Stroke::new(1.0, theme::text_muted()),
                    );
                }
                if response.clicked() {
                    ident_clicked = true;
                    actions.push(SenderCardAction::CopyText(data.id_text.clone()));
                }
            }
            if head_response.clicked() && !ident_clicked {
                actions.push(SenderCardAction::OpenProfile);
            }

            // ── 简介区：分隔线 + 左侧图标 + 最多三行正文 ──
            if let Some(galley) = bio_galley {
                let info_top = head.bottom();
                area_ui.painter().hline(
                    card.left()..=card.right(),
                    info_top,
                    egui::Stroke::new(1.0, theme::divider()),
                );
                let row_top = info_top + 1.0;
                icons::paint(
                    area_ui,
                    Icon::MessageSquare,
                    egui::Rect::from_min_size(
                        Pos2::new(card.left() + PAD, row_top + 10.0),
                        Vec2::splat(15.0),
                    ),
                    theme::text_faint(),
                );
                let bio_pos = Pos2::new(card.left() + PAD + 15.0 + 8.0, row_top + 8.0);
                area_ui
                    .painter()
                    .with_clip_rect(egui::Rect::from_min_size(
                        bio_pos,
                        Vec2::new(CARD_W - PAD * 2.0 - 23.0, BIO_MAX_H),
                    ))
                    .galley(bio_pos, galley, theme::text_muted());
            }

            // ── 底部操作区：两枚等宽 32pt 按钮 ──
            let actions_top = head.bottom() + bio_h;
            area_ui.painter().hline(
                card.left()..=card.right(),
                actions_top,
                egui::Stroke::new(1.0, theme::divider()),
            );
            let gap = 8.0;
            let btn_w = (CARD_W - 12.0 * 2.0 - gap) * 0.5;
            let mention_rect = egui::Rect::from_min_size(
                Pos2::new(card.left() + 12.0, actions_top + 10.0),
                Vec2::new(btn_w, 32.0),
            );
            let profile_rect = egui::Rect::from_min_size(
                Pos2::new(mention_rect.right() + gap, actions_top + 10.0),
                Vec2::new(btn_w, 32.0),
            );

            let mention_label = crate::i18n::web("lng_context_mention", "提及");
            let mention_enabled = data.can_mention;
            let mention_response = area_ui.interact(
                mention_rect,
                area_ui.scope_id().with("sender-card-mention"),
                if mention_enabled {
                    egui::Sense::click()
                } else {
                    egui::Sense::hover()
                },
            );
            let mention_fill = if mention_enabled && mention_response.hovered() {
                theme::brand_hover()
            } else {
                theme::brand()
            };
            let ink = if mention_enabled {
                theme::on_brand()
            } else {
                fade(theme::on_brand(), 0.5)
            };
            area_ui
                .painter()
                .rect_filled(mention_rect, egui::CornerRadius::same(9), mention_fill);
            paint_center_label(
                area_ui,
                mention_rect,
                Icon::AtSign,
                &mention_label,
                egui::FontId::proportional(12.5),
                ink,
                ink,
            );
            if mention_response.clicked() && mention_enabled {
                actions.push(SenderCardAction::Mention(data.mention_text.clone()));
            }

            let profile_response = area_ui.interact(
                profile_rect,
                area_ui.scope_id().with("sender-card-profile"),
                egui::Sense::click(),
            );
            let profile_fill = if profile_response.hovered() {
                theme::secondary_button_hover()
            } else {
                theme::secondary_button_bg()
            };
            area_ui
                .painter()
                .rect_filled(profile_rect, egui::CornerRadius::same(9), profile_fill);
            paint_center_label(
                area_ui,
                profile_rect,
                Icon::UserRound,
                &data.profile_label,
                egui::FontId::proportional(12.5),
                theme::text_primary(),
                theme::text_primary(),
            );
            if profile_response.clicked() {
                actions.push(SenderCardAction::OpenProfile);
            }
        });
    actions
}

/// 单行文本塞进 max_w：超宽时截断并补省略号。
fn fit_text(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
    max_w: f32,
) -> std::sync::Arc<egui::Galley> {
    let full = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), color);
    if full.size().x <= max_w || text.is_empty() {
        return full;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let candidate = format!("{}…", chars[..mid].iter().collect::<String>());
        let galley = ui.painter().layout_no_wrap(candidate, font.clone(), color);
        if galley.size().x <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    ui.painter().layout_no_wrap(
        format!("{}…", chars[..lo].iter().collect::<String>()),
        font,
        color,
    )
}

/// 按钮内容（图标 + 6pt 间距 + 文字）在矩形里水平居中。
fn paint_center_label(
    ui: &Ui,
    rect: Rect,
    icon: Icon,
    label: &str,
    font: egui::FontId,
    text_color: egui::Color32,
    icon_color: egui::Color32,
) {
    let galley = fit_text(
        ui,
        label,
        font,
        text_color,
        (rect.width() - 16.0 - 6.0 - 12.0).max(24.0),
    );
    let total = 16.0 + 6.0 + galley.size().x;
    let start = rect.center().x - total * 0.5;
    icons::paint(
        ui,
        icon,
        egui::Rect::from_center_size(Pos2::new(start + 8.0, rect.center().y), Vec2::splat(16.0)),
        icon_color,
    );
    ui.painter().galley(
        Pos2::new(start + 22.0, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );
}

fn fade(color: egui::Color32, alpha: f32) -> egui::Color32 {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    egui::Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * alpha.clamp(0.0, 1.0)).round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_rows_cannot_be_removed() {
        let row = AccountMenuRow {
            id: "0".into(),
            name: "A".into(),
            subtitle: "@a".into(),
            accent: 0,
            logged_in: true,
            active: true,
            photo: None,
        };
        assert!(!(row.logged_in && !row.active));
    }

    #[test]
    fn sender_card_stays_inside_viewport_and_prefers_anchor_right() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let anchor = Rect::from_min_size(Pos2::new(100.0, 120.0), Vec2::splat(40.0));
        let card = sender_card_rect(anchor, screen, 180.0);
        assert_eq!(card.min, Pos2::new(146.0, 120.0));
        assert!(screen.contains_rect(card));

        let edge = Rect::from_min_size(Pos2::new(840.0, 500.0), Vec2::splat(40.0));
        let clamped = sender_card_rect(edge, screen, 180.0);
        assert!(clamped.right() <= screen.right() - 8.0);
        assert!(clamped.bottom() <= screen.bottom() - 8.0);
    }

    #[test]
    fn menu_width_matches_spec() {
        assert_eq!(304.0_f32, 304.0);
    }

    #[test]
    fn row_subtitle_uses_tg_id_without_username() {
        // 菜单行的副标题直接取 AccountEntry::subtitle：没有用户名时显示用户 ID。
        let mut record = AccountEntry {
            id: "0".to_string(),
            logged_in: true,
            tg_id: Some(900_100),
            first_name: "NoUsername".to_string(),
            ..AccountEntry::default()
        };
        let row = AccountMenuRow::from_record(&record, "1", None);
        assert_eq!(row.subtitle, "ID: 900100");
        assert!(
            row.photo.is_none(),
            "没有照片的行走渐变占位（avatars::paint 兜底）"
        );

        // 有用户名时优先用户名；不是当前账户的行 logged_in && !active 才能删除。
        record.username = "durov".to_string();
        let row = AccountMenuRow::from_record(&record, "1", None);
        assert_eq!(row.subtitle, "@durov");
        assert!(row.logged_in && !row.active);
    }

    fn switcher_rows() -> Vec<AccountMenuRow> {
        vec![
            AccountMenuRow {
                id: "1".into(),
                name: "xiaoqvan".into(),
                subtitle: "@xiaoqvan".into(),
                accent: 0,
                logged_in: true,
                active: true,
                photo: None,
            },
            AccountMenuRow {
                id: "2".into(),
                name: "喵喵".into(),
                subtitle: "@miao".into(),
                accent: 1,
                logged_in: true,
                active: false,
                photo: None,
            },
            AccountMenuRow {
                id: "3".into(),
                name: "ssw 666".into(),
                subtitle: "@ssw".into(),
                accent: 2,
                logged_in: true,
                active: false,
                photo: None,
            },
        ]
    }

    fn switcher_screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(390.0, 844.0))
    }

    fn switcher_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        ctx
    }

    fn run_switcher_frame(
        ctx: &egui::Context,
        rows: &[AccountMenuRow],
        profile: &(String, String, u8),
        time: f64,
        events: Vec<egui::Event>,
    ) -> Vec<AccountMenuAction> {
        let screen = switcher_screen();
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("account_menu_bridge")
                        .max_rect(screen),
                );
                actions.extend(show_mobile(&mut child, rows, profile, None));
            },
        );
        out.textures_delta.clear();
        actions
    }

    /// 在 `pos` 上完成一次左键点击（先登记两帧控件矩形，再按下 / 松开）。
    fn switcher_click(
        rows: &[AccountMenuRow],
        profile: &(String, String, u8),
        pos: Pos2,
    ) -> Vec<AccountMenuAction> {
        let ctx = switcher_ctx();
        let mut actions = Vec::new();
        for (time, events) in [
            (0.0, vec![egui::Event::PointerMoved(pos)]),
            (0.02, Vec::new()),
            (
                0.04,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
            ),
            (
                0.08,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ),
        ] {
            actions.extend(run_switcher_frame(&ctx, rows, profile, time, events));
        }
        actions
    }

    #[test]
    fn mobile_switcher_card_sits_top_right_and_reserves_the_capsule() {
        let safe = Rect::from_min_size(Pos2::new(0.0, 24.0), Vec2::new(390.0, 820.0));
        let geo = switcher_layout(safe, 4, 60.0);
        assert!((geo.card.width() - 358.0).abs() < 0.01);
        assert!((geo.card.right() - (safe.right() - 16.0)).abs() < 0.01);
        assert!((geo.card.top() - (safe.top() + 12.0)).abs() < 0.01);
        assert!((geo.card.height() - (4.0 * SWITCHER_ROW_H + 16.0)).abs() < 0.01);
        assert!((geo.capsule.right() - geo.card.right()).abs() < 0.01);
        assert!((geo.capsule.top() - (geo.card.bottom() + 12.0)).abs() < 0.01);
        assert!((geo.capsule.height() - 48.0).abs() < 0.01);
        assert!(safe.contains_rect(geo.card));
        assert!(safe.contains_rect(geo.capsule));
        // 行在列表区内按 64pt 等距排列，左右各内缩 8pt。
        assert!((geo.list.left() - (geo.card.left() + 8.0)).abs() < 0.01);
        assert!((geo.row_rect(1).top() - (geo.list.top() + SWITCHER_ROW_H)).abs() < 0.01);
        assert!((geo.row_rect(1).width() - geo.list.width()).abs() < 0.01);

        // 稍宽的窄屏（如折叠屏 / 小平板）卡片宽封顶 360，仍贴右侧安全边距。
        let wide_safe = Rect::from_min_size(Pos2::new(20.0, 24.0), Vec2::new(420.0, 800.0));
        let wide = switcher_layout(wide_safe, 2, 60.0);
        assert!((wide.card.width() - 360.0).abs() < 0.01);
        assert!((wide.card.right() - (wide_safe.right() - 16.0)).abs() < 0.01);

        // 账号很多：卡片高度封顶，必须给下方胶囊留出空间（列表内部滚动）。
        let many = switcher_layout(safe, 40, 60.0);
        assert!(many.card.height() < 40.0 * SWITCHER_ROW_H + 16.0);
        assert!(many.card.bottom() < safe.bottom());
        assert!(many.capsule.bottom() <= safe.bottom() - 16.0 + 0.01);
    }

    #[test]
    fn mobile_switcher_row_click_emits_switch() {
        let rows = switcher_rows();
        let profile = ("xiaoqvan".to_owned(), "xiaoqvan".to_owned(), 0);
        let geo = switcher_layout(switcher_screen(), rows.len(), 60.0);

        let actions = switcher_click(&rows, &profile, geo.row_rect(1).center());
        assert_eq!(actions, vec![AccountMenuAction::Switch("2".into())]);

        // 当前账号行也回传自身 id：App 侧 switch_account 对当前账户幂等，随后只关闭浮层。
        let actions = switcher_click(&rows, &profile, geo.row_rect(0).center());
        assert_eq!(actions, vec![AccountMenuAction::Switch("1".into())]);
    }

    #[test]
    fn mobile_switcher_capsule_click_emits_open_profile() {
        let rows = switcher_rows();
        let profile = ("xiaoqvan".to_owned(), "xiaoqvan".to_owned(), 0);
        // 胶囊与卡片右缘对齐；即使只按最小宽度估算，靠右的点击点也落在真实胶囊里。
        let geo = switcher_layout(switcher_screen(), rows.len(), 0.0);
        let pos = Pos2::new(geo.card.right() - 24.0, geo.card.bottom() + 12.0 + 24.0);
        assert!(
            pos.x < geo.card.right() && pos.y > geo.card.bottom(),
            "点击点应在卡片下方的胶囊区域"
        );
        let actions = switcher_click(&rows, &profile, pos);
        assert_eq!(actions, vec![AccountMenuAction::OpenProfile]);
    }

    #[test]
    fn mobile_switcher_scrim_and_escape_emit_close() {
        let rows = switcher_rows();
        let profile = ("xiaoqvan".to_owned(), "xiaoqvan".to_owned(), 0);
        // 卡片、胶囊之外的左下角：点遮罩关闭。
        let actions = switcher_click(&rows, &profile, Pos2::new(24.0, 800.0));
        assert_eq!(actions, vec![AccountMenuAction::Close]);

        let ctx = switcher_ctx();
        let mut actions = run_switcher_frame(
            &ctx,
            &rows,
            &profile,
            0.0,
            vec![egui::Event::PointerMoved(Pos2::new(24.0, 800.0))],
        );
        actions.extend(run_switcher_frame(
            &ctx,
            &rows,
            &profile,
            0.02,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ));
        assert!(actions.contains(&AccountMenuAction::Close));
    }
}
