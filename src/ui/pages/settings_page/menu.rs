//! 设置主页菜单：分组条目定义、彩色磁贴、分组卡、导航行与右值文本。

use crate::data::settings_page::SettingsPage;
use crate::settings::Settings;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

use super::SettingsAction;

fn tile(base: Color32) -> (Color32, Color32) {
    if theme::is_dark() {
        (
            Color32::from_rgba_premultiplied(base.r(), base.g(), base.b(), 40),
            base,
        )
    } else {
        // 浅色主题：低饱和底色 + 原色图标
        let bg = Color32::from_rgb(
            (base.r() as u16 * 3 / 10 + 0xb3) as u8,
            (base.g() as u16 * 3 / 10 + 0xb3) as u8,
            (base.b() as u16 * 3 / 10 + 0xb3) as u8,
        );
        (bg, base)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuBalance {
    Wallet,
    Stars,
    GramRevenue,
}

/// 副标题片段：副标题是若干翻译键拼起来的模板串（`${t(a)}, ${t(b)}`）
/// 这里按同一形状建模，不再把成品中文写死在条目上。
#[derive(Clone, Copy)]
enum Seg {
    /// 当前语言包 → 打包英文 → 中文兜底。
    Uni(&'static str, &'static str),
    /// `own.*` 自有文案 key：直接查 own.json。
    Own(&'static str),
    /// 不可翻译的数据（@用户名 这类）。
    Lit(&'static str),
}

impl Seg {
    fn text(self) -> String {
        match self {
            Self::Uni(key, zh) => crate::i18n::tr(key, zh),
            Self::Own(key) => crate::i18n::tr_owned(key),
            Self::Lit(text) => text.to_string(),
        }
    }
}

/// 副标题：各段按 ", " 连接。
fn join_segments(segs: &[Seg]) -> String {
    segs.iter()
        .map(|seg| seg.text())
        .collect::<Vec<_>>()
        .join(", ")
}

/// 设置菜单条目。
struct MenuItem {
    /// 用户可见标题；挂了 `title_key` 时只作语言包中文兜底。
    title: &'static str,
    /// 语言包 key（对应设置主页同一行入口）；None = 自有文案。
    title_key: Option<&'static str>,
    /// 副标题 text-xs + mt-0.5：由翻译键拼装（语言包 key / 自有 key /
    /// 不可翻译的字面量，段间 ", " 连接）。
    /// 余额行没有副标题（行更矮）。
    subtitle: Option<&'static [Seg]>,
    icon: Icon,
    /// None = 无磁贴（余额行用图标本身颜色）
    tile_base: Option<Color32>,
    page: Option<SettingsPage>,
    /// 右侧余额列；None = 不渲染
    balance: Option<MenuBalance>,
    /// 右侧箭头，默认显示；纯余额行不显示
    chevron: bool,
    /// Telegram 彩色/单色 SVG 图标（TgIcon，优先级高于 Lucide icon）
    tg: Option<crate::ui::components::tg_icons::TgIcon>,
}

impl MenuItem {
    /// 带 36px 彩色磁贴 + 副标题的导航行。
    fn nav(
        title: &'static str,
        subtitle: &'static [Seg],
        icon: Icon,
        tile_base: Color32,
        page: SettingsPage,
    ) -> Self {
        Self {
            title,
            title_key: None,
            subtitle: Some(subtitle),
            icon,
            tile_base: Some(tile_base),
            page: Some(page),
            balance: None,
            chevron: true,
            tg: None,
        }
    }

    /// 无磁贴、右侧显示余额、无 chevron 的余额行（钱包 / Stars / Gram 收入）。
    /// `tg` = SettingsList 用的 TgIcon（gram-colored / star-colored / gram-earnings）。
    fn balance(
        title: &'static str,
        icon: Icon,
        balance: MenuBalance,
        page: SettingsPage,
        tg: crate::ui::components::tg_icons::TgIcon,
    ) -> Self {
        Self {
            title,
            title_key: None,
            subtitle: None,
            icon,
            tile_base: None,
            page: Some(page),
            balance: Some(balance),
            chevron: false,
            tg: Some(tg),
        }
    }

    /// 无路由的动作行（官方群组）。
    fn action(
        title: &'static str,
        subtitle: &'static [Seg],
        icon: Icon,
        tile_base: Color32,
    ) -> Self {
        Self {
            title,
            title_key: None,
            subtitle: Some(subtitle),
            icon,
            tile_base: Some(tile_base),
            page: None,
            balance: None,
            chevron: true,
            tg: None,
        }
    }

    /// 挂 语言包 key：绘制时按当前语言包取标题，`title` 作语言包中文兜底。
    fn with_key(mut self, key: &'static str) -> Self {
        self.title_key = Some(key);
        self
    }
}

fn groups(include_developer: bool) -> Vec<Vec<MenuItem>> {
    const TEAL: Color32 = Color32::from_rgb(0x0d, 0x94, 0x88);
    const PURPLE: Color32 = Color32::from_rgb(0x93, 0x33, 0xea);
    const AMBER: Color32 = Color32::from_rgb(0xd9, 0x77, 0x06);
    const ROSE: Color32 = Color32::from_rgb(0xe1, 0x1d, 0x48);
    const INDIGO: Color32 = Color32::from_rgb(0x4f, 0x46, 0xe5);
    const GREEN: Color32 = Color32::from_rgb(0x16, 0xa3, 0x4a);
    const ORANGE: Color32 = Color32::from_rgb(0xea, 0x58, 0x0c);
    const CYAN: Color32 = Color32::from_rgb(0x08, 0x91, 0xb2);
    const BLUE: Color32 = Color32::from_rgb(0x25, 0x63, 0xeb);
    const VIOLET: Color32 = Color32::from_rgb(0x7c, 0x3a, 0xed);
    const SLATE: Color32 = Color32::from_rgb(0x47, 0x55, 0x69);
    /// 只有 debug 的「开发者选项」菜单项用它（H8）。
    #[cfg(debug_assertions)]
    const RED: Color32 = Color32::from_rgb(0xdc, 0x26, 0x26);

    let all = vec![
        vec![MenuItem::balance(
            "WalletTitle",
            Icon::Star,
            MenuBalance::Wallet,
            SettingsPage::Wallet,
            crate::ui::components::tg_icons::TgIcon::GramColored,
        )
        .with_key("WalletAttachMoney")],
        vec![MenuItem::nav(
            "MyProfile",
            &[
                Seg::Uni("FirstNameSmall", "FirstNameSmall"),
                Seg::Own("AccDescrProfilePicture"),
                Seg::Uni("Username", "UseProxyUsername"),
            ],
            Icon::User,
            TEAL,
            SettingsPage::EditProfile,
        )
        .with_key("MyProfile")],
        vec![
            MenuItem::nav(
                "ChangeChannelNameColor2",
                &[
                    Seg::Uni("ChatSettings", "ChatSettings"),
                    Seg::Uni("ChatWallpaper", "ChatBackground"),
                ],
                Icon::Palette,
                PURPLE,
                SettingsPage::Appearance,
            )
            .with_key("Appearance"),
            MenuItem::nav(
                "Filters",
                &[Seg::Own("own.web.settingslist_myfolders_e7e74b1d")],
                Icon::Folder,
                AMBER,
                SettingsPage::Folders,
            )
            .with_key("Filters"),
            MenuItem::nav(
                "NotificationsAndSounds",
                &[
                    Seg::Own("own.web.settingslist_desktopnotifications_2bdcc489"),
                    Seg::Own("own.web.settingslist_notificationsettings_5a42a53c"),
                ],
                Icon::Bell,
                ROSE,
                SettingsPage::Notifications,
            )
            .with_key("NotificationsAndSounds"),
        ],
        vec![
            MenuItem::nav(
                "PrivacySettings",
                &[
                    Seg::Uni("TwoStepVerification", "TwoStepVerification"),
                    Seg::Uni("BlockedUsers", "BlockedUsers"),
                    Seg::Uni("PrivacyTitle", "PrivacyTitle"),
                ],
                Icon::Shield,
                INDIGO,
                SettingsPage::Privacy,
            )
            .with_key("PrivacySettings"),
            MenuItem::nav(
                "DataSettings",
                &[
                    Seg::Uni("AutomaticMediaDownload", "AutoDownloadMedia"),
                    Seg::Own("own.web.settingslist_managelocalstorage_c049c593"),
                ],
                Icon::Database,
                GREEN,
                SettingsPage::Storage,
            )
            .with_key("DataSettings"),
            MenuItem::nav(
                "Devices",
                &[
                    Seg::Own("own.web.settingslist_showsessions_e46a22b2"),
                    Seg::Uni("TerminateSession", "TerminateSession"),
                ],
                Icon::Monitor,
                ORANGE,
                SettingsPage::Devices,
            )
            .with_key("Devices"),
        ],
        vec![
            MenuItem::nav(
                "ProxySettings",
                &[
                    Seg::Uni("DisableProxy", "DisableProxy"),
                    Seg::Uni("AddProxy", "AddProxy"),
                ],
                Icon::Wifi,
                CYAN,
                SettingsPage::Proxy,
            )
            .with_key("ProxySettings"),
            MenuItem::nav(
                "Language",
                &[Seg::Lit("LanguageName")],
                Icon::Globe,
                BLUE,
                SettingsPage::Language,
            )
            .with_key("Language"),
            MenuItem::nav(
                "own.settings-misc.i_assistant_5341ec29",
                &[Seg::Own("own.web.aisettings_listsubtitle_c63ebe47")],
                Icon::Sparkles,
                PURPLE,
                SettingsPage::Ai,
            ),
            MenuItem::nav(
                "TranslateMessages",
                &[Seg::Own("own.web.translatesettings_listsubtitle_93e3ed69")],
                Icon::Languages,
                VIOLET,
                SettingsPage::Translate,
            ),
            MenuItem::nav(
                "PrivacyAdvanced",
                &[Seg::Own("own.web.settingslist_systemsubtitle_aa31f129")],
                Icon::Settings,
                SLATE,
                SettingsPage::Advanced,
            )
            .with_key("PrivacyAdvanced"),
        ],
        vec![
            MenuItem::balance(
                "MenuTelegramStars",
                Icon::Star,
                MenuBalance::Stars,
                SettingsPage::Stars,
                crate::ui::components::tg_icons::TgIcon::StarColored,
            )
            .with_key("MenuTelegramStars"),
            MenuItem::balance(
                "GramEarnings",
                Icon::Sparkles,
                MenuBalance::GramRevenue,
                SettingsPage::GramRevenue,
                crate::ui::components::tg_icons::TgIcon::GramEarnings,
            )
            .with_key("GramEarnings"),
        ],
        vec![MenuItem::action(
            "own.web.tdeeeg_official_group_084423be",
            &[Seg::Lit("@tdeeeg")],
            Icon::MessagesSquare,
            AMBER,
        )],
    ];
    // 开发者选项单独成组（debugMode 时 push 到菜单末尾）。
    // 只在 debug 构建出现：release 里连这个菜单项都不编译（H8）。
    #[cfg(debug_assertions)]
    let all = if include_developer {
        let mut all = all;
        all.push(vec![MenuItem::nav(
            "own.web.developer_options_e3046cc9",
            // 开发者选项文案硬编码，不接翻译键（H9）。
            &[Seg::Lit("发送 TDLib 方法, 更新日志, 开发者工具")],
            Icon::Code,
            RED,
            SettingsPage::Developer,
        )]);
        all
    } else {
        all
    };
    #[cfg(not(debug_assertions))]
    let _ = include_developer;
    all
}

// ── 局部通用组件（设置页专用）────────────────────────

/// 菜单分组卡（rounded-2xl 16、白 55% / 深灰 800 45%、描边 white/50 / gray-700/40）。
fn menu_card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let dark = theme::is_dark();
    let fill = if dark {
        Color32::from_rgba_premultiplied(0x1f, 0x29, 0x37, 0x73)
    } else {
        Color32::from_rgba_premultiplied(0xff, 0xff, 0xff, 0x8c)
    };
    let stroke = if dark {
        Color32::from_rgba_premultiplied(0x37, 0x41, 0x51, 0x66)
    } else {
        Color32::from_rgba_premultiplied(0xff, 0xff, 0xff, 0x80)
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::same(0))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_width(width);
            // 分组卡里行与行紧挨着：去掉 egui 默认 item_spacing，
            // 否则每行之间会多出 2~4px「上下边距」。
            ui.spacing_mut().item_spacing.y = 0.0;
            add(ui)
        })
        .inner
}

/// 设置菜单行：36 磁贴 + 18 图标 + 标题/副标题 + 余额列 + chevron。
fn nav_row(
    ui: &mut Ui,
    item: &MenuItem,
    active: bool,
    subtitle: &str,
    right: &str,
    first: bool,
    last: bool,
) -> Response {
    let has_sub = !subtitle.is_empty();
    let width = ui.available_width();
    // 左侧 12 边距 + 磁贴（36+12）或图标（20+12）；右侧 chevron 22、余额列按文字宽度。
    let left_pad = 12.0 + if item.tile_base.is_some() { 48.0 } else { 32.0 };
    let chevron_w = if item.chevron { 22.0 } else { 0.0 };
    let right_w = if right.is_empty() {
        0.0
    } else {
        let g = ui.painter().layout_no_wrap(
            right.to_owned(),
            egui::FontId::proportional(14.0),
            theme::text_muted(),
        );
        g.size().x + 10.0
    };
    let text_max = (width - left_pad - 12.0 - chevron_w - right_w).max(40.0);
    let title = match item.title_key {
        Some(key) => crate::i18n::tr(key, item.title),
        // 没挂语言包 key 的条目（AI 助手 / 翻译等）也要走一次翻译表。
        None => crate::i18n::tr_owned(item.title),
    };
    // 标题 / 副标题都已按翻译键解析成最终文案，直接排版（不再走 tr_owned 的二次翻译）。
    // 自动换行：英文长副标题 / 窄屏不再被单行省略（paint_truncated）截断。
    let title_g = widgets::wrap_galley_raw(ui, &title, 14.0, theme::text_primary(), text_max);
    let sub_g = has_sub
        .then(|| widgets::wrap_galley_raw(ui, subtitle, 12.0, theme::text_muted(), text_max));
    let text_h = title_g.size().y + sub_g.as_ref().map_or(0.0, |galley| 2.0 + galley.size().y);
    // px-3 py-2.5（12/10），最小行高保持原值；内容多行时随行数增长。
    let height = (text_h + 20.0).max(if has_sub { 58.0 } else { 40.0 });
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    // 行高亮要落在分组卡 1px 描边内侧（overflow-hidden + border 的效果）：
    // 水平永远内缩 1px；首行上边、末行下边各内缩 1px；内圆角 = 外圆角 16 - 1 = 15。
    // 不然高亮会盖住卡片描边，圆角处看起来「差 1px 没对齐」。
    let mut hl = rect;
    hl.min.x += 1.0;
    hl.max.x -= 1.0;
    if first {
        hl.min.y += 1.0;
    }
    if last {
        hl.max.y -= 1.0;
    }
    let radius = CornerRadius {
        nw: if first { 15 } else { 0 },
        ne: if first { 15 } else { 0 },
        sw: if last { 15 } else { 0 },
        se: if last { 15 } else { 0 },
    };
    if active {
        ui.painter().rect_filled(hl, radius, theme::selected_bg());
    } else if resp.hovered() {
        ui.painter().rect_filled(hl, radius, theme::list_hover());
    }

    let mut x = rect.left() + 12.0;
    match item.tile_base {
        Some(base) => {
            let (bg, fg) = if active {
                (theme::brand(), theme::on_brand())
            } else {
                tile(base)
            };
            let tile_rect =
                Rect::from_center_size(Pos2::new(x + 18.0, rect.center().y), Vec2::splat(36.0));
            ui.painter().rect_filled(tile_rect, 12.0, bg);
            if active {
                widgets::hover_shadow(ui, tile_rect, 12.0);
            }
            icons::paint(
                ui,
                item.icon,
                Rect::from_center_size(tile_rect.center(), Vec2::splat(18.0)),
                fg,
            );
            x += 36.0 + 12.0;
        }
        None => {
            let icon_rect =
                Rect::from_center_size(Pos2::new(x + 10.0, rect.center().y), Vec2::splat(20.0));
            match item.tg {
                Some(tg) => {
                    crate::ui::components::tg_icons::paint(ui, tg, icon_rect, theme::text_primary())
                }
                None => icons::paint(ui, item.icon, icon_rect, theme::text_faint()),
            }
            x += 20.0 + 12.0;
        }
    }

    let top = rect.center().y - text_h * 0.5;
    widgets::paint_wrapped(ui, Pos2::new(x, top), &title_g, theme::text_primary());
    if let Some(g) = &sub_g {
        widgets::paint_wrapped(
            ui,
            Pos2::new(x, top + title_g.size().y + 2.0),
            g,
            theme::text_muted(),
        );
    }
    if !right.is_empty() {
        let g = ui.painter().layout_no_wrap(
            right.to_owned(),
            egui::FontId::proportional(14.0),
            theme::text_muted(),
        );
        ui.painter().galley(
            Pos2::new(
                rect.right() - 12.0 - chevron_w - g.size().x,
                rect.center().y - g.size().y * 0.5,
            ),
            g,
            theme::text_muted(),
        );
    }
    if item.chevron {
        icons::paint(
            ui,
            Icon::ChevronRight,
            Rect::from_center_size(
                Pos2::new(rect.right() - 12.0 - 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::text_faint(),
        );
    }
    resp
}

/// 菜单行的副标题：跟随当前设置值（语言 / 代理 / AI / 翻译的状态），
/// 其余条目按翻译键拼装。
fn menu_subtitle(item: &MenuItem, settings: &Settings) -> String {
    match item.page {
        Some(SettingsPage::Language) => settings.language.label().to_string(),
        Some(SettingsPage::Proxy) if settings.proxy.enabled => {
            crate::i18n::tr_owned("own.web.settingslist_proxyenabled_f2f0528f")
        }
        Some(SettingsPage::Ai) if !settings.ai.enabled => {
            crate::i18n::tr_owned("own.web.settingslist_statedisabled_f005ad40")
        }
        Some(SettingsPage::Translate) if !settings.translate.enabled => {
            crate::i18n::tr_owned("own.web.settingslist_statedisabled_f005ad40")
        }
        _ => item.subtitle.map(join_segments).unwrap_or_default(),
    }
}

/// 千分位。
fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// 菜单行右侧的实时值（SettingsList 的余额列）：为 0 时不渲染。
fn menu_right(item: &MenuItem, settings: &Settings) -> String {
    match item.balance {
        Some(MenuBalance::Wallet) => {
            let text = settings.wallet.gram_balance.trim();
            if text.parse::<f32>().unwrap_or(0.0) > 0.0 {
                text.to_owned()
            } else {
                String::new()
            }
        }
        Some(MenuBalance::Stars) => {
            if settings.wallet.stars_balance == 0 {
                String::new()
            } else {
                group_digits(settings.wallet.stars_balance as u64)
            }
        }
        Some(MenuBalance::GramRevenue) => {
            let text = settings.wallet.gram_revenue.trim();
            if text.parse::<f32>().unwrap_or(0.0) > 0.0 {
                text.to_owned()
            } else {
                String::new()
            }
        }
        None => String::new(),
    }
}

/// 余额入口是否展示：
/// - 钱包：没有钱包 / 余额为空（拉取失败）时整行隐藏；
/// - Gram 收入：收入为空时整行隐藏；
/// - Stars：入口始终显示（样常驻），余额为空只省略右侧数字。
fn menu_item_visible(item: &MenuItem, settings: &Settings) -> bool {
    match item.balance {
        Some(MenuBalance::Stars) => true,
        Some(_) => !menu_right(item, settings).is_empty(),
        None => true,
    }
}

/// 设置主页资料入口（顶部「个人信息」卡）：头像 + 名字 + @用户名。
///
/// 位置在音乐入口之上：宿主按「资料入口 → 音乐入口 → 菜单列表」的顺序调用。
pub fn settings_profile_entry(
    ui: &mut Ui,
    profile: &(String, String, u8),
    self_photo: Option<&crate::store::models::AvatarPhoto>,
) -> SettingsAction {
    let mut action = SettingsAction::None;
    ui.add_space(6.0); // pt-1.5

    // ── 资料入口：px-2.5 pb-1.5，hover 磨砂圆角卡 + 阴影 ──
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 10,
            right: 10,
            top: 0,
            bottom: 6,
        })
        .show(ui, |ui| {
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 68.0), Sense::click());
            if resp.hovered() {
                widgets::hover_shadow(ui, rect, 16.0);
                ui.painter().rect_filled(rect, 16.0, theme::list_hover());
            }
            let avatar =
                Rect::from_min_size(rect.left_top() + egui::vec2(10.0, 10.0), Vec2::splat(48.0));
            crate::ui::components::avatars::paint(
                ui,
                avatar,
                &profile.0,
                profile.2,
                self_photo,
                100,
                true,
                crate::tdlib::queue::Priority::High,
            );
            let x = avatar.right() + 12.0;
            widgets::text(
                ui,
                Pos2::new(x, rect.top() + 14.0),
                &profile.0,
                14.0,
                theme::text_primary(),
            );
            // @用户名 text-[11px] text-gray-400 mt-0.5
            widgets::text(
                ui,
                Pos2::new(x, rect.top() + 36.0),
                &profile.1,
                11.0,
                theme::text_faint(),
            );
            icons::paint(
                ui,
                Icon::ChevronRight,
                Rect::from_center_size(
                    Pos2::new(rect.right() - 20.0, rect.center().y),
                    Vec2::splat(16.0),
                ),
                theme::text_faint(),
            );
            if resp.clicked() {
                action = SettingsAction::OpenProfile;
            }
        });

    action
}

/// 设置主页菜单（左栏）；资料入口由 [`settings_profile_entry`] 单独绘制。
pub fn settings_menu(
    ui: &mut Ui,
    tdlib_version: &str,
    current: SettingsPage,
    settings: &mut Settings,
) -> SettingsAction {
    let mut action = SettingsAction::None;

    // ── 菜单列表：px-2.5，组间距 6，底部不留白 ──
    // 横向内边距必须放在滚动区**里面**：放在外面
    // 会把滚动区连同滚动条一起往里挤，滚动条就贴不到左栏右边缘了。
    // 底部不留内边距：滚到底时最后一张卡片直接贴到左栏底边，不再露出一条底色缝。
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 0,
            right: 0,
            top: 0,
            bottom: 0,
        })
        .show(ui, |ui| {
            // 滚动条贴到分栏线：滚动区跨过面板 4pt 内边距（菜单卡片会跟着宽 4pt）
            let mut list_ui = crate::ui::scroll_ui_to_split(ui);
            crate::ui::components::touch_scroll::prepare(&list_ui, "settings_menu_scroll");
            crate::ui::components::touch_scroll::vertical("settings_menu_scroll")
                .content_margin(egui::Margin {
                    left: 10,
                    right: 10,
                    top: 0,
                    bottom: 0,
                })
                .auto_shrink([false, false])
                .show(&mut list_ui, |ui| {
                    // 只有 debug 构建才带「开发者选项」组；release 不能去 pop 最后一组，
                    // 否则会把本来一直显示的「TDEEEG 官方群组」误当成开发者选项藏起来。
                    #[cfg(debug_assertions)]
                    let include_developer = settings.advanced.debug_mode;
                    #[cfg(not(debug_assertions))]
                    let include_developer = false;
                    let all_groups = groups(include_developer);
                    for group in all_groups {
                        // 钱包 / Stars / Gram 收入：余额为空时整行不展示；整组空了就不画卡片。
                        let group: Vec<MenuItem> = group
                            .into_iter()
                            .filter(|item| menu_item_visible(item, settings))
                            .collect();
                        if group.is_empty() {
                            continue;
                        }
                        let group_len = group.len();
                        menu_card(ui, |ui| {
                            for (i, item) in group.iter().enumerate() {
                                let active =
                                    item.page.is_some() && item.page == Some(current.root());
                                let right = menu_right(item, settings);
                                let subtitle = menu_subtitle(item, settings);
                                let row = nav_row(
                                    ui,
                                    item,
                                    active,
                                    &subtitle,
                                    &right,
                                    i == 0,
                                    i + 1 == group_len,
                                );
                                if row.clicked() {
                                    action = match item.page {
                                        Some(page) => SettingsAction::Open(page),
                                        None => SettingsAction::NotImplemented(item.title),
                                    };
                                }
                            }
                        });
                        ui.add_space(6.0);
                    }

                    // 版本行：pt-3 pb-2，两段 11px 文本 + 竖线分隔，居中
                    let (rect, ver_resp) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
                    // 版本行：应用版本 + 架构（编译期）+ TDLib 版本（getOption("version")）
                    let app = format!(
                        "TDEEEG v{} · {}",
                        env!("CARGO_PKG_VERSION"),
                        std::env::consts::ARCH
                    );
                    let sep = "|";
                    let tdlib = if tdlib_version.is_empty() {
                        "TDLib".to_owned()
                    } else {
                        format!("TDLib {tdlib_version}")
                    };
                    let font = egui::FontId::proportional(11.0);
                    let color_app = if settings.advanced.debug_mode {
                        theme::brand()
                    } else {
                        theme::text_faint()
                    };
                    let color = theme::text_faint();
                    let ga = ui
                        .painter()
                        .layout_no_wrap(app.to_owned(), font.clone(), color_app);
                    let gs = ui
                        .painter()
                        .layout_no_wrap(sep.to_owned(), font.clone(), color);
                    let gt = ui.painter().layout_no_wrap(tdlib.to_owned(), font, color);
                    let gap = 8.0;
                    let total = ga.size().x + gs.size().x + gt.size().x + gap * 2.0;
                    let y = rect.top() + 14.0;
                    let mut x = rect.center().x - total * 0.5;
                    let aw = ga.size().x;
                    ui.painter().galley(Pos2::new(x, y), ga, color_app);
                    x += aw + gap;
                    let sw = gs.size().x;
                    ui.painter().galley(Pos2::new(x, y), gs, color);
                    x += sw + gap;
                    ui.painter().galley(Pos2::new(x, y), gt, color);
                    // 版本号 2 秒内连点 5 次切换开发者选项（仅 debug 构建存在，H8）。
                    #[cfg(debug_assertions)]
                    if ver_resp.clicked() {
                        let click_id = ui.make_persistent_id("settings_version_clicks");
                        let now = ui.input(|i| i.time);
                        let (last, count) =
                            ui.data(|d| d.get_temp::<(f64, u32)>(click_id).unwrap_or((0.0, 0)));
                        let (last, count) = if now - last > 2.0 {
                            (now, 1)
                        } else {
                            (now, count + 1)
                        };
                        if count >= 5 {
                            settings.advanced.debug_mode = !settings.advanced.debug_mode;
                            ui.data_mut(|d| d.insert_temp(click_id, (now, 0)));
                        } else {
                            ui.data_mut(|d| d.insert_temp(click_id, (last, count)));
                        }
                    }
                    #[cfg(not(debug_assertions))]
                    let _ = &ver_resp;
                    // 透明导航栏下菜单滚到底时版本行要能停到手势条上方。
                    ui.add_space(crate::ui::bottom_scroll_pad(ui));
                });
        });

    action
}

// ── 外观页 ──────────────────────────────────────────────────
