//! 登录页（手机号 + 二维码 + 登录设置入口）。
//!
//! 页面状态在 auth::AuthSession
//! 本文件只画 UI 并把用户操作返回成 auth::AuthAction。
//!
//! 布局：内容宽 800pt 水平+垂直居中，左右两栏各半，中间 1px 竖分隔线。
//! 左栏是手机号登录，右栏是扫码登录；右上角是登录设置入口（弹窗在 ui::pages::login_settings）。

use eframe::egui::{
    self, Align, Color32, FontId, Key, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::auth::{AuthAction, AuthPending, AuthSession};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::emoji;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::{avatars, loaders, qr, settings_kit, widgets};
use crate::ui::overlays::account_menu::AccountMenuRow;

#[derive(Default)]
pub struct LoginPage {
    /// 页面内部瞬态（例如输入框请求焦点）
    pub initialized: bool,
    /// 从「设置 → 高级 → 添加账户」进来：左上角显示「返回」，可退回设置页
    pub add_account: bool,
    /// 「已登录其他账户」下拉是否展开
    pub account_menu_open: bool,
}

/// 内容容器 w-200 = 800pt。
const CONTENT_W: f32 = 800.0;
/// 左栏控件最大宽 max-w-xs = 320pt。
const CONTROL_W: f32 = 320.0;
/// 输入行 / 按钮统一高度 h-10 = 40pt。
const CONTROL_H: f32 = 40.0;
/// 已登录账户按钮高度（py-2.5 + 32pt 头像 ≈ 52pt）。
const SWITCH_H: f32 = 52.0;
/// 已登录账户提示行高度（text-xs 单行；mb-2 的 8pt 单独算）。
const SWITCH_HINT_H: f32 = 16.0;
/// 登录页是否双栏（左手机号 + 右二维码）。Android 不提供二维码登录，恒为单栏。
pub(super) fn two_column_login(width: f32, on_android: bool) -> bool {
    width >= 680.0 && !on_android
}

/// 二维码容器 w-55 = 220pt。
const QR_SIDE: f32 = 220.0;

/// 画登录页，返回需要 App 发给 TDLib 的请求。
///
/// `accounts`：其它已登录账户（不含当前正在登录的账户），用于「已登录其他账户？」切换；
/// `online`：TDLib 连接是否就绪，二维码等待态据此显示「获取二维码 / 连接 Telegram」。
pub fn ui(
    page: &mut LoginPage,
    ui: &mut Ui,
    auth: &mut AuthSession,
    accounts: &[AccountMenuRow],
    online: bool,
) -> Vec<AuthAction> {
    let mut actions: Vec<AuthAction> = Vec::new();
    let area = ui.available_rect_before_wrap();
    if area.width() < 80.0 || area.height() < 80.0 {
        return actions;
    }
    page.initialized = true;

    // 桌面宽窗对齐 800pt 双栏；窄窗收敛为单栏，避免两栏互相挤压。
    // Android 没有二维码登录入口：无论横竖屏 / 平板都只画手机号单栏，不出现二维码区。
    let two_column = two_column_login(area.width(), cfg!(target_os = "android"));
    let content_w = if two_column {
        CONTENT_W.min((area.width() - 48.0).max(640.0))
    } else {
        440.0_f32.min((area.width() - 32.0).max(280.0))
    };
    let content_h = (area.height() - 32.0).max(280.0);
    let content = Rect::from_center_size(area.center(), Vec2::new(content_w, content_h));

    if two_column {
        let sep_x = content.center().x;
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(sep_x - 0.5, content.top()),
                Vec2::new(1.0, content.height()),
            ),
            0.0,
            theme::divider(),
        );
    }

    if auth.country_open && ui.input(|i| i.key_pressed(Key::Escape)) {
        auth.country_open = false;
        auth.country_query.clear();
    }

    // 国家下拉的开关状态：上一帧是否展开，用于打开当帧给搜索框抢焦点
    let prev_country_open: bool = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(country_open_prev_id()).unwrap_or(false));

    // 右上角「登录设置」入口
    settings_entry(ui, area, &mut actions);

    // 「添加账户」进来的登录页有上一级（设置 → 高级）；初始登录流程没有
    if page.add_account && back_entry(ui, area) {
        actions.push(AuthAction::CancelAddAccount);
    }

    let (left_rect, right_rect) = if two_column {
        let sep_x = content.center().x;
        (
            Rect::from_min_max(content.min, Pos2::new(sep_x - 1.0, content.max.y)),
            Rect::from_min_max(Pos2::new(sep_x + 1.0, content.min.y), content.max),
        )
    } else {
        (content, Rect::NOTHING)
    };
    let country_button = left_column(ui, page, left_rect, auth, accounts, &mut actions);
    if two_column {
        right_column(ui, right_rect, auth, online, &mut actions);
    }

    // 国家/地区下拉浮层（Foreground，压在页面控件之上）
    let panel_rect = if auth.country_open {
        country_dropdown(ui, auth, country_button, !prev_country_open)
    } else {
        None
    };

    // 点击下拉外部关闭。注意点击事件在松手帧触发，这里用「按下」判断，
    // 打开下拉的那次点击（松手帧）不会把它自己立刻关掉。
    if auth.country_open && ui.input(|i| i.pointer.any_pressed()) {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            let inside_button = country_button.map(|r| r.contains(pos)).unwrap_or(false);
            let inside_panel = panel_rect.map(|r| r.contains(pos)).unwrap_or(false);
            if !inside_button && !inside_panel {
                auth.country_open = false;
                auth.country_query.clear();
            }
        }
    }
    ui.ctx().data_mut(|d| {
        d.insert_temp(country_open_prev_id(), auth.country_open);
    });

    // 重复登录确认框：用户在这一帧里做出决定（ModalChoice）。
    if auth.duplicate_login.is_some() {
        duplicate_login_dialog(ui.ctx(), auth, &mut actions);
    }

    actions
}

/// 重复登录确认框。
///
/// 文案 key：AccountAlreadyLoggedIn / AccountSwitch / Cancel，标题用 AppName。
/// 画法走设置页统一的 kit::modal_dialog（V5：页面不自绘遮罩卡片）。
fn duplicate_login_dialog(
    ctx: &egui::Context,
    auth: &mut AuthSession,
    actions: &mut Vec<AuthAction>,
) {
    let Some(prompt) = auth.duplicate_login.clone() else {
        return;
    };
    let title = crate::i18n::tr("AppName", "Telegram");
    let body = crate::i18n::tr("AccountAlreadyLoggedIn", "该帐号已在此应用中登录。");
    let detail = format!("{} · {}", prompt.account_name, prompt.account_subtitle);
    let phone = prompt.phone.clone();
    let switch_label = crate::i18n::tr("AccountSwitch", "切换");
    let cancel_label = crate::i18n::tr("Cancel", "取消");

    let outcome = settings_kit::modal_dialog(
        ctx,
        "login-duplicate-account",
        &title,
        420.0,
        |ui: &mut Ui| {
            modal_paragraph(ui, &body, 14.0, theme::text_primary());
            ui.add_space(12.0);
            // 目标账户：昵称 + @username / 号码，让用户看清要切到哪一个
            modal_paragraph(ui, &detail, 13.0, theme::brand());
            ui.add_space(6.0);
            modal_paragraph(ui, &phone, 13.0, theme::text_muted());
        },
        Some(|ui: &mut Ui| -> settings_kit::ModalChoice {
            if settings_kit::small_button(ui, &switch_label, true) {
                return settings_kit::ModalChoice::Primary;
            }
            if settings_kit::small_button(ui, &cancel_label, false) {
                return settings_kit::ModalChoice::Close;
            }
            settings_kit::ModalChoice::None
        }),
    );

    if outcome.primary {
        auth.duplicate_login = None;
        actions.push(AuthAction::SwitchToDuplicateAccount(prompt.account_id));
    } else if outcome.closed {
        auth.duplicate_login = None;
        actions.push(AuthAction::DismissDuplicateLogin);
    }
}

/// 弹窗正文：按可用宽度折行（卡片宽度由 kit 决定）。
fn modal_paragraph(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = ui.available_width().max(40.0);
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
}

fn country_open_prev_id() -> egui::Id {
    egui::Id::unique("login_country_open_prev")
}

// ── 右上角登录设置入口 ─────────────────────────────────────

fn settings_entry(ui: &mut Ui, area: Rect, actions: &mut Vec<AuthAction>) {
    // 弹窗状态在 App 的 LoginSettings 里，页面拿不到；ui::pages::login_settings 每帧把 open
    // 写进 ctx 临时数据，这里读上一帧的值画选中态（差一帧无感）。
    let open = ui.ctx().data(|d| {
        d.get_temp::<bool>(login_settings_open_id())
            .unwrap_or(false)
    });

    let rect_w = 96.0;
    let rect = Rect::from_min_size(
        Pos2::new(area.right() - 16.0 - rect_w, area.top() + 16.0),
        Vec2::new(rect_w, 30.0),
    );
    let resp = ui.interact(
        rect,
        ui.scope_id().with("login_settings_entry"),
        Sense::click(),
    );
    let hovered = resp.hovered();
    let color = if open {
        theme::brand()
    } else if hovered {
        theme::text_primary()
    } else {
        theme::text_faint()
    };
    let fill = if open {
        theme::brand_softer()
    } else if hovered {
        theme::hover_bg()
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, 8.0, fill);
    }
    icons::paint(
        ui,
        Icon::Settings,
        Rect::from_center_size(
            Pos2::new(rect.left() + 10.0 + 7.0, rect.center().y),
            Vec2::splat(14.0),
        ),
        color,
    );
    let settings_label = crate::i18n::tr("Settings", "设置");
    let g = ui
        .painter()
        .layout_no_wrap(settings_label, FontId::proportional(12.0), color);
    ui.painter().galley(
        Pos2::new(
            rect.left() + 10.0 + 14.0 + 4.0,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        color,
    );
    if resp.clicked() {
        // App 会按 ToggleLoginSettings 翻转 LoginSettings.open；这里同步写一份给按钮选中态。
        ui.ctx()
            .data_mut(|d| d.insert_temp(login_settings_open_id(), !open));
        actions.push(AuthAction::ToggleLoginSettings);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
}

fn login_settings_open_id() -> egui::Id {
    egui::Id::unique("login_settings_open")
}

/// 左上角「返回」（样式与右上角「登录设置」入口对称）：仅「添加账户」入口显示。
fn back_entry(ui: &mut Ui, area: Rect) -> bool {
    let rect_w = 72.0;
    let rect = Rect::from_min_size(
        Pos2::new(area.left() + 16.0, area.top() + 16.0),
        Vec2::new(rect_w, 30.0),
    );
    let resp = ui.interact(rect, ui.scope_id().with("login_back"), Sense::click());
    let hovered = resp.hovered();
    let color = if hovered {
        theme::text_primary()
    } else {
        theme::text_faint()
    };
    let fill = if hovered {
        theme::hover_bg()
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, 8.0, fill);
    }
    icons::paint(
        ui,
        Icon::ChevronLeft,
        Rect::from_center_size(
            Pos2::new(rect.left() + 10.0 + 7.0, rect.center().y),
            Vec2::splat(14.0),
        ),
        color,
    );
    let back_label = crate::i18n::tr("Back", "返回");
    let g = ui
        .painter()
        .layout_no_wrap(back_label, FontId::proportional(12.0), color);
    ui.painter().galley(
        Pos2::new(
            rect.left() + 10.0 + 14.0 + 4.0,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        color,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

// ── 左栏：手机号登录 ───────────────────────────────────────

/// 画左栏，返回国家/地区按钮的矩形（下拉要贴着它定位）。
fn left_column(
    ui: &mut Ui,
    page: &mut LoginPage,
    rect: Rect,
    auth: &mut AuthSession,
    accounts: &[AccountMenuRow],
    actions: &mut Vec<AuthAction>,
) -> Option<Rect> {
    let cx = rect.center().x;
    let cw = CONTROL_W.min((rect.width() - 64.0).max(180.0));
    let left = cx - cw * 0.5;

    // 警告框要参与垂直居中，先按内容宽度排一版拿到高度
    let notice_galley = auth.notice.as_ref().map(|notice| {
        let width = cw - 24.0;
        ui.painter().layout(
            notice.clone(),
            FontId::proportional(12.0),
            theme::brand(),
            width.max(80.0),
        )
    });
    let notice_h = notice_galley
        .as_ref()
        .map(|g| g.size().y + 20.0)
        .unwrap_or(0.0);

    // 已登录账户切换块（mt-8 32 + 提示 16 + mb-2 8 + 按钮 52）
    let switch_h = if accounts.is_empty() {
        0.0
    } else {
        32.0 + SWITCH_HINT_H + 8.0 + SWITCH_H
    };

    // 标题 24 + 间距 8 + 说明两行 40 + 间距 24 + 三个控件 + 账户切换 + 警告
    let controls_h = CONTROL_H * 3.0 + 8.0 * 2.0;
    let total_h = 24.0
        + 8.0
        + 40.0
        + 24.0
        + controls_h
        + switch_h
        + if notice_galley.is_some() {
            16.0 + notice_h
        } else {
            0.0
        };
    let mut y = rect.center().y - total_h * 0.5;

    // 标题 / 说明：
    let title = crate::i18n::tr("YourPhone", "您的手机号码");
    centered_line(ui, cx, y, &title, 20.0, theme::text_primary());
    y += 24.0 + 8.0;
    let start = crate::i18n::tr("StartText", "请确认您的国际电话区号并输入您的手机号码。");
    let mut start_lines = start.lines();
    let line1 = start_lines.next().unwrap_or_default();
    let line2 = start_lines.next().unwrap_or_default();
    centered_line(ui, cx, y, line1, 14.0, theme::text_muted());
    centered_line(ui, cx, y + 20.0, line2, 14.0, theme::text_muted());
    y += 40.0 + 24.0;

    let country_rect = Rect::from_min_size(Pos2::new(left, y), Vec2::new(cw, CONTROL_H));
    country_button(ui, country_rect, auth);
    y += CONTROL_H + 8.0;

    let phone_enter = phone_field(
        ui,
        Rect::from_min_size(Pos2::new(left, y), Vec2::new(cw, CONTROL_H)),
        auth,
    );
    y += CONTROL_H + 8.0;

    next_button(
        ui,
        Rect::from_min_size(Pos2::new(left, y), Vec2::new(cw, CONTROL_H)),
        auth,
        actions,
    );
    if phone_enter && !auth.is_pending() {
        if let Some(phone) = auth.phone_e164() {
            auth.set_pending(AuthPending::Phone);
            actions.push(AuthAction::SetPhone(phone));
        }
    }
    y += CONTROL_H;

    // 已登录账户切换（LoginView 的「已登录其他账户？点击切换」）
    if !accounts.is_empty() {
        y += 32.0;
        y += account_switch(ui, page, Pos2::new(left, y), cw, accounts, actions);
    }

    if let Some(galley) = notice_galley {
        y += 16.0;
        let box_rect = Rect::from_min_size(Pos2::new(left, y), Vec2::new(cw, notice_h));
        ui.painter()
            .rect_filled(box_rect, 8.0, theme::brand_softer());
        ui.painter().galley(
            Pos2::new(box_rect.left() + 12.0, box_rect.top() + 10.0),
            galley,
            theme::brand(),
        );
    }

    Some(country_rect)
}

// ── 已登录账户切换（LoginView 的「已登录其他账户？」）──────

/// 提示行 + 当前账户按钮 + 向上展开的账户列表（下拉向上弹）。
///
/// 返回本块占用的高度（提示 16 + 间距 8 + 按钮 52），调用方据此布局。
fn account_switch(
    ui: &mut Ui,
    page: &mut LoginPage,
    origin: Pos2,
    width: f32,
    accounts: &[AccountMenuRow],
    actions: &mut Vec<AuthAction>,
) -> f32 {
    let hint = crate::i18n::web("login.switchBackHint", "已登录其他账户？点击切换");
    let hint_color = theme::text_faint();
    let hint_galley = ui
        .painter()
        .layout_no_wrap(hint, FontId::proportional(12.0), hint_color);
    ui.painter().galley(origin, hint_galley, hint_color);

    let btn_rect = Rect::from_min_size(
        Pos2::new(origin.x, origin.y + SWITCH_HINT_H + 8.0),
        Vec2::new(width, SWITCH_H),
    );
    let resp = ui.interact(
        btn_rect,
        ui.scope_id().with("login_account_switch"),
        Sense::click(),
    );
    let hovered = resp.hovered();
    if hovered || page.account_menu_open {
        ui.painter()
            .rect_filled(btn_rect, 12.0, theme::brand_softer());
    }
    let border = if page.account_menu_open || hovered {
        theme::brand()
    } else {
        theme::divider()
    };
    ui.painter()
        .rect_stroke(btn_rect, 12.0, Stroke::new(1.0, border), StrokeKind::Inside);

    let first = &accounts[0];
    let avatar_rect = Rect::from_min_size(
        Pos2::new(btn_rect.left() + 12.0, btn_rect.center().y - 16.0),
        Vec2::splat(32.0),
    );
    avatars::paint(
        ui,
        avatar_rect,
        &first.name,
        first.accent,
        first.photo.as_ref(),
        100,
        false,
        Priority::High,
    );
    let text_left = avatar_rect.right() + 12.0;
    let text_right = btn_rect.right() - 32.0;
    paint_two_lines(
        ui,
        Rect::from_min_max(
            Pos2::new(text_left, btn_rect.top()),
            Pos2::new(text_right, btn_rect.bottom()),
        ),
        &first.name,
        &first.subtitle,
    );
    icons::paint(
        ui,
        Icon::ChevronDown,
        Rect::from_center_size(
            Pos2::new(btn_rect.right() - 20.0, btn_rect.center().y),
            Vec2::splat(14.0),
        ),
        if hovered {
            theme::brand()
        } else {
            theme::text_faint()
        },
    );
    if resp.clicked() {
        page.account_menu_open = !page.account_menu_open;
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);

    if page.account_menu_open && !accounts.is_empty() {
        let row_h = 56.0;
        let panel_h = ((accounts.len() as f32) * row_h + 8.0).min(300.0);
        // 在页面底部时向上弹（bottom-full）；这里有空间就向下弹，避免压住「下一步」。
        let space_below = ui.ctx().content_rect().bottom() - btn_rect.bottom() - 8.0;
        let top = if space_below >= panel_h {
            btn_rect.bottom() + 4.0
        } else {
            (btn_rect.top() - 4.0 - panel_h).max(8.0)
        };
        let panel = Rect::from_min_size(
            Pos2::new(btn_rect.left(), top),
            Vec2::new(btn_rect.width(), panel_h),
        );
        let mut chosen: Option<String> = None;
        let mut clicked_inside = false;
        egui::Area::new(egui::Id::unique("login_account_switch_popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(panel.min)
            .show(ui.ctx(), |ui| {
                ui.set_width(panel.width());
                egui::Frame::new()
                    .fill(theme::card_bg())
                    .stroke(Stroke::new(1.0, theme::divider()))
                    .corner_radius(12)
                    .shadow(theme::glass_shadow())
                    .inner_margin(egui::Margin::same(4))
                    .show(ui, |ui| {
                        ui.set_width(panel.width() - 8.0);
                        let scroll_salt = "login_account_switch_scroll";
                        crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
                        crate::ui::components::touch_scroll::vertical(scroll_salt)
                            .max_height(panel_h - 8.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for row in accounts {
                                    let (rect, row_resp) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), row_h - 4.0),
                                        Sense::click(),
                                    );
                                    if row_resp.hovered() {
                                        ui.painter().rect_filled(rect, 8.0, theme::list_hover());
                                    }
                                    let av = Rect::from_min_size(
                                        Pos2::new(rect.left() + 8.0, rect.center().y - 16.0),
                                        Vec2::splat(32.0),
                                    );
                                    avatars::paint(
                                        ui,
                                        av,
                                        &row.name,
                                        row.accent,
                                        row.photo.as_ref(),
                                        100,
                                        false,
                                        Priority::Normal,
                                    );
                                    paint_two_lines(
                                        ui,
                                        Rect::from_min_max(
                                            Pos2::new(av.right() + 10.0, rect.top() + 6.0),
                                            Pos2::new(rect.right() - 8.0, rect.bottom() - 6.0),
                                        ),
                                        &row.name,
                                        &row.subtitle,
                                    );
                                    if row_resp.clicked() {
                                        clicked_inside = true;
                                        chosen = Some(row.id.clone());
                                    }
                                }
                            });
                    });
            });
        // 点击外部关闭：按下帧判断，避免打开它的那次点击立刻把自己关掉。
        if !clicked_inside && ui.input(|i| i.pointer.any_pressed()) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if !btn_rect.contains(pos) && !panel.contains(pos) {
                    page.account_menu_open = false;
                }
            }
        }
        if let Some(id) = chosen {
            page.account_menu_open = false;
            actions.push(AuthAction::SwitchAccount(id));
        }
    }

    SWITCH_HINT_H + 8.0 + SWITCH_H
}

/// 两行文本（主标题 + 副标题），超出裁剪区自动截断。
fn paint_two_lines(ui: &Ui, rect: Rect, title: &str, subtitle: &str) {
    if rect.height() < 12.0 {
        return;
    }
    let mid = rect.center().y;
    let title_g = ui.painter().layout_no_wrap(
        title.to_owned(),
        FontId::proportional(14.0),
        theme::text_primary(),
    );
    ui.painter()
        .with_clip_rect(Rect::from_min_max(rect.min, Pos2::new(rect.right(), mid)))
        .galley(
            Pos2::new(rect.left(), mid - 2.0 - title_g.size().y),
            title_g,
            theme::text_primary(),
        );
    if subtitle.is_empty() {
        return;
    }
    let sub_g = ui.painter().layout_no_wrap(
        subtitle.to_owned(),
        FontId::proportional(12.0),
        theme::text_faint(),
    );
    ui.painter()
        .with_clip_rect(Rect::from_min_max(Pos2::new(rect.left(), mid), rect.max))
        .galley(
            Pos2::new(rect.left(), mid + 2.0),
            sub_g,
            theme::text_faint(),
        );
}

/// 国家/地区选择按钮：40pt 高、圆角 10、1px 描边。
fn country_button(ui: &mut Ui, rect: Rect, auth: &mut AuthSession) {
    let pending = auth.is_pending();
    let resp = ui.interact(
        rect,
        ui.scope_id().with("login_country_button"),
        if pending {
            Sense::hover()
        } else {
            Sense::click()
        },
    );
    let hovered = resp.hovered() && !pending;
    let stroke_color = if auth.country_open {
        theme::brand()
    } else if hovered {
        theme::text_faint()
    } else {
        theme::divider()
    };
    ui.painter().rect_stroke(
        rect,
        10.0,
        Stroke::new(1.0, stroke_color),
        StrokeKind::Inside,
    );

    let country = auth.country();
    let label = country.map(|c| c.display_name().to_owned());
    if let Some(country) = country {
        paint_flag(
            ui,
            Pos2::new(rect.left() + 12.0, rect.center().y - 9.0),
            &country.flag,
            &country.code,
            14.0,
            theme::text_muted(),
        );
    } else {
        paint_blank_flag(ui, rect);
    }
    let name_color = if label.is_some() {
        theme::text_primary()
    } else {
        theme::text_faint()
    };
    let text = label.unwrap_or_else(|| crate::i18n::tr("ChooseCountry", "选择国家/地区"));
    let text_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 34.0, rect.top()),
        Pos2::new(rect.right() - 34.0, rect.bottom()),
    );
    let g = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(14.0), name_color);
    ui.painter().with_clip_rect(text_rect).galley(
        Pos2::new(text_rect.left(), rect.center().y - g.size().y * 0.5),
        g,
        name_color,
    );
    let chevron_color = if auth.country_open || hovered {
        theme::brand()
    } else {
        theme::text_faint()
    };
    icons::paint(
        ui,
        Icon::ChevronDown,
        Rect::from_center_size(
            Pos2::new(rect.right() - 12.0 - 7.0, rect.center().y),
            Vec2::splat(14.0),
        ),
        chevron_color,
    );

    if resp.clicked() && !pending {
        auth.country_open = !auth.country_open;
        auth.country_query.clear();
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
}

/// 手机号输入行：`+` 和号码都在输入框文本里（就是这样），文字、光标和占位符
/// 天然对齐；格式化由 auth::phone_display 负责。
fn phone_field(ui: &mut Ui, rect: Rect, auth: &mut AuthSession) -> bool {
    let pending = auth.is_pending();

    let edit_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 12.0, rect.top() + 4.0),
        Pos2::new(rect.right() - 12.0, rect.bottom() - 4.0),
    );
    let mut focused = false;
    let mut response_enter = false;
    if !pending {
        let mut text = auth.phone_display();
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(edit_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        child.spacing_mut().item_spacing.x = 0.0;
        let resp = child.add(
            egui::TextEdit::singleline(&mut text)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::same(0))
                .text_color(theme::text_primary())
                .hint_text(
                    egui::RichText::new(crate::i18n::tr("PhoneNumber", "手机号码"))
                        .color(theme::text_faint()),
                )
                .font(FontId::proportional(14.0))
                .desired_width(edit_rect.width()),
        );
        focused = resp.has_focus();
        response_enter = resp.has_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        if resp.changed() {
            auth.set_phone_input(&text);
            // 格式化会插入空格/连字符，缓冲区长度随之变化；把光标放到末尾，否则
            // 继续输入会插到旧位置（样是替换 value + 光标到末尾）。
            let display = auth.phone_display();
            if display != text {
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), resp.id) {
                    let cursor = egui::text::CCursorRange::one(egui::text::CCursor::new(
                        display.chars().count(),
                    ));
                    state.cursor.set_char_range(Some(cursor));
                    egui::TextEdit::store_state(ui.ctx(), resp.id, state);
                }
            }
        }
    }

    let stroke_color = if focused {
        theme::brand()
    } else {
        theme::divider()
    };
    ui.painter().rect_stroke(
        rect,
        10.0,
        Stroke::new(1.0, stroke_color),
        StrokeKind::Inside,
    );

    let enter = response_enter && !pending;

    // pending：输入框锁定，只显示当前号码（同样走格式化文本，避免样式跳变）
    if pending {
        let display = auth.phone_display();
        let g =
            ui.painter()
                .layout_no_wrap(display, FontId::proportional(14.0), theme::text_muted());
        ui.painter().galley(
            Pos2::new(edit_rect.left(), rect.center().y - g.size().y * 0.5),
            g,
            theme::text_muted(),
        );
    }
    enter
}

/// 「下一步」品牌色实心按钮；pending 时左侧加载指示 + 禁用。
fn next_button(ui: &mut Ui, rect: Rect, auth: &mut AuthSession, actions: &mut Vec<AuthAction>) {
    let pending = auth.is_pending();
    let enabled = auth.phone_e164().is_some() && !pending;
    let resp = ui.interact(
        rect,
        ui.scope_id().with("login_next_button"),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let fill = if enabled {
        if resp.hovered() {
            theme::blend(theme::brand(), Color32::WHITE, 0.15)
        } else {
            theme::brand()
        }
    } else {
        theme::segmented_track()
    };
    ui.painter().rect_filled(rect, 10.0, fill);

    let text_color = if enabled {
        theme::on_brand()
    } else {
        theme::text_faint()
    };
    let next_label = crate::i18n::tr("Next", "下一步");
    let g = ui
        .painter()
        .layout_no_wrap(next_label, FontId::proportional(14.0), text_color);
    if pending {
        // 左侧 16pt 加载指示 + 文字
        let total = 16.0 + 6.0 + g.size().x;
        let left = rect.center().x - total * 0.5;
        loaders::paint_indeterminate(
            ui,
            Rect::from_center_size(Pos2::new(left + 8.0, rect.center().y), Vec2::splat(16.0)),
            theme::text_muted(),
        );
        ui.painter().galley(
            Pos2::new(left + 22.0, rect.center().y - g.size().y * 0.5),
            g,
            text_color,
        );
    } else {
        ui.painter().galley(
            Pos2::new(
                rect.center().x - g.size().x * 0.5,
                rect.center().y - g.size().y * 0.5,
            ),
            g,
            text_color,
        );
    }

    if resp.clicked() && enabled {
        if let Some(phone) = auth.phone_e164() {
            auth.set_pending(AuthPending::Phone);
            actions.push(AuthAction::SetPhone(phone));
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
}

// ── 国家/地区下拉 ─────────────────────────────────────────

fn country_dropdown(
    ui: &mut Ui,
    auth: &mut AuthSession,
    button: Option<Rect>,
    just_opened: bool,
) -> Option<Rect> {
    let button = button?;
    let width = button.width().max(160.0);
    let panel_pos = Pos2::new(button.left(), button.bottom() + 4.0);

    let mut panel_rect = Rect::NOTHING;
    egui::Area::new(egui::Id::unique("login_country_dropdown"))
        .order(egui::Order::Foreground)
        .fixed_pos(panel_pos)
        .show(ui.ctx(), |ui| {
            ui.set_width(width);
            let frame = egui::Frame::new()
                .fill(theme::card_bg())
                .stroke(Stroke::new(1.0, theme::divider()))
                .corner_radius(10)
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(width - 16.0);
                    // 顶部搜索框，打开时自动聚焦
                    let (search_rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
                    ui.painter()
                        .rect_filled(search_rect, 8.0, theme::segmented_track());
                    ui.painter().rect_stroke(
                        search_rect,
                        8.0,
                        Stroke::new(1.0, theme::divider()),
                        StrokeKind::Inside,
                    );
                    let inner = search_rect.shrink2(Vec2::new(8.0, 4.0));
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(inner)
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    child.spacing_mut().item_spacing.x = 0.0;
                    let resp = child.add(
                        egui::TextEdit::singleline(&mut auth.country_query)
                            .frame(egui::Frame::NONE)
                            .margin(egui::Margin::same(0))
                            .text_color(theme::text_primary())
                            .hint_text(
                                egui::RichText::new(crate::i18n::tr(
                                    "ChooseCountry",
                                    "选择国家/地区",
                                ))
                                .color(theme::text_faint()),
                            )
                            .font(FontId::proportional(13.0))
                            .desired_width(inner.width()),
                    );
                    if just_opened {
                        resp.request_focus();
                    }
                    ui.add_space(6.0);

                    // 列表：最多 240pt 高可滚动；支持 ↑/↓/Enter/Esc 键盘选择。
                    let mut picked: Option<String> = None;
                    let list = auth.filtered_countries();
                    let selected_id = egui::Id::unique("login_country_selected");
                    let mut selected = ui
                        .ctx()
                        .data(|d| d.get_temp::<usize>(selected_id))
                        .unwrap_or(0);
                    if !list.is_empty() {
                        selected = selected.min(list.len() - 1);
                        if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                            selected = (selected + 1).min(list.len() - 1);
                        }
                        if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                            selected = selected.saturating_sub(1);
                        }
                        if ui.input(|i| i.key_pressed(Key::Enter)) {
                            picked = Some(list[selected].code.clone());
                        }
                        ui.ctx().data_mut(|d| d.insert_temp(selected_id, selected));
                    }
                    let scroll_salt = "login_country_scroll";
                    crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
                    crate::ui::components::touch_scroll::vertical(scroll_salt)
                        .max_height(240.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if list.is_empty() {
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 44.0),
                                    Sense::hover(),
                                );
                                let color = theme::text_faint();
                                let g = ui.painter().layout_no_wrap(
                                    crate::i18n::tr_text("没有匹配的国家/地区"),
                                    FontId::proportional(12.0),
                                    color,
                                );
                                ui.painter().galley(
                                    Pos2::new(
                                        rect.center().x - g.size().x * 0.5,
                                        rect.center().y - g.size().y * 0.5,
                                    ),
                                    g,
                                    color,
                                );
                                return;
                            }
                            for (index, country) in list.iter().enumerate() {
                                let selected =
                                    country.code == auth.country_code || index == selected;
                                let (row, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 30.0),
                                    Sense::click(),
                                );
                                if selected {
                                    ui.painter().rect_filled(row, 6.0, theme::brand_softer());
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(row, 6.0, theme::list_hover());
                                }
                                let name_color = if selected {
                                    theme::brand()
                                } else {
                                    theme::text_primary()
                                };
                                paint_flag(
                                    ui,
                                    Pos2::new(row.left() + 4.0, row.center().y - 9.0),
                                    &country.flag,
                                    &country.code,
                                    14.0,
                                    theme::text_muted(),
                                );
                                let name_rect = Rect::from_min_max(
                                    Pos2::new(row.left() + 28.0, row.top()),
                                    Pos2::new(row.right() - 54.0, row.bottom()),
                                );
                                let g = ui.painter().layout_no_wrap(
                                    country.display_name().to_owned(),
                                    FontId::proportional(13.5),
                                    name_color,
                                );
                                ui.painter().with_clip_rect(name_rect).galley(
                                    Pos2::new(name_rect.left(), row.center().y - g.size().y * 0.5),
                                    g,
                                    name_color,
                                );
                                let calling = format!("+{}", country.primary_calling_code());
                                let code_color = theme::text_faint();
                                let cg = ui.painter().layout_no_wrap(
                                    calling,
                                    FontId::proportional(11.0),
                                    code_color,
                                );
                                ui.painter().galley(
                                    Pos2::new(
                                        row.right() - 6.0 - cg.size().x,
                                        row.center().y - cg.size().y * 0.5,
                                    ),
                                    cg,
                                    code_color,
                                );
                                if resp.clicked() {
                                    picked = Some(country.code.clone());
                                }
                            }
                        });
                    if let Some(code) = picked {
                        auth.select_country(&code);
                        auth.country_open = false;
                        auth.country_query.clear();
                    }
                });
            panel_rect = frame.response.rect;
        });
    Some(panel_rect)
}

// ── 右栏：二维码登录 ───────────────────────────────────────

fn right_column(
    ui: &mut Ui,
    rect: Rect,
    auth: &AuthSession,
    online: bool,
    actions: &mut Vec<AuthAction>,
) {
    let cx = rect.center().x;
    let qr_side = QR_SIDE.min((rect.width() - 48.0).max(120.0));
    let title = crate::i18n::tr(
        "LoginWithQrCodeTitle",
        "使用移动设备上的 Telegram 客户端扫码登录",
    );
    let steps = [
        crate::i18n::tr("LoginWithQrCodeStep1", "打开您手机上的 Telegram"),
        crate::i18n::tr(
            "LoginWithQrCodeStep2",
            "请转到“设置” > “设备” > “关联桌面设备”",
        ),
        crate::i18n::tr("LoginWithQrCodeStep3", "扫描二维码以登录"),
    ];

    let step_wrap = (rect.width() - 48.0).max(160.0).min(340.0);
    let step_color = theme::text_muted();
    let step_galleys: Vec<_> = steps
        .iter()
        .map(|step| {
            ui.painter().layout(
                (*step).to_owned(),
                FontId::proportional(14.0),
                step_color,
                step_wrap,
            )
        })
        .collect();
    let steps_w = step_galleys
        .iter()
        .map(|g| g.size().x)
        .fold(0.0_f32, f32::max);
    let steps_h: f32 = step_galleys.iter().map(|g| g.size().y).sum::<f32>()
        + 8.0 * (step_galleys.len().saturating_sub(1) as f32);

    let title_g = ui.painter().layout_no_wrap(
        title.to_owned(),
        FontId::proportional(20.0),
        theme::text_primary(),
    );
    let total_h = qr_side + 24.0 + title_g.size().y + 16.0 + steps_h;
    let top = rect.center().y - total_h * 0.5;

    // 二维码容器：220×220、圆角 16、1px 边框、内边距 8，可点击
    let qr_rect = Rect::from_min_size(Pos2::new(cx - qr_side * 0.5, top), Vec2::splat(qr_side));
    let resp = ui.interact(qr_rect, ui.scope_id().with("login_qr_box"), Sense::click());
    let border = if resp.hovered() {
        theme::brand()
    } else {
        theme::divider()
    };
    // 白色卡片本身也圆角，二维码图片的方形白底会和卡片融为一体。
    ui.painter().rect_filled(qr_rect, 16.0, Color32::WHITE);
    ui.painter()
        .rect_stroke(qr_rect, 16.0, Stroke::new(1.0, border), StrokeKind::Inside);
    let inner = qr_rect.shrink(8.0);
    if auth.qr_link.is_empty() {
        if auth.qr_waiting() {
            // 已经发过 requestQrCodeAuthentication，等 TDLib 回链接：加载环 + 真实状态。
            // 连不上服务器时链接不会来，这里明确写「正在连接 Telegram」，而不是假装可点。
            widgets::spinner_at(
                ui,
                Rect::from_center_size(Pos2::new(cx, qr_rect.center().y - 14.0), Vec2::splat(28.0)),
            );
            let label = if online {
                crate::i18n::tr_own("正在获取二维码…")
            } else {
                crate::i18n::tr_own("正在连接 Telegram…")
            };
            centered_line(
                ui,
                cx,
                qr_rect.center().y + 20.0,
                &label,
                14.0,
                theme::text_muted(),
            );
            // 迟迟连不上（代理写错 / 无网络）时说清楚原因，别让用户一直等二维码。
            let stuck = auth
                .qr_requested_at
                .map(|at| at.elapsed() >= std::time::Duration::from_secs(8))
                .unwrap_or(false);
            if !online && stuck {
                centered_line(
                    ui,
                    cx,
                    qr_rect.center().y + 44.0,
                    &crate::i18n::tr_own("无法连接 Telegram，请检查网络或代理设置"),
                    12.0,
                    theme::text_faint(),
                );
            }
        } else {
            icons::paint(
                ui,
                Icon::QrCode,
                Rect::from_center_size(Pos2::new(cx, qr_rect.center().y - 14.0), Vec2::splat(48.0)),
                theme::text_faint(),
            );
            centered_line(
                ui,
                cx,
                qr_rect.center().y + 22.0,
                &crate::i18n::web("login.clickToShowQr", "点击显示二维码"),
                14.0,
                theme::text_muted(),
            );
        }
    } else {
        qr::draw(ui, inner, &auth.qr_link);
    }
    // startQrLogin：已有链接就复用；没有链接时点击立即重发一次（App 侧会清退避）。
    if resp.clicked() && auth.qr_link.is_empty() {
        actions.push(AuthAction::RequestQrCode);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);

    let mut y = top + qr_side + 24.0;
    ui.painter().galley(
        Pos2::new(cx - title_g.size().x * 0.5, y),
        title_g.clone(),
        theme::text_primary(),
    );
    y += title_g.size().y + 16.0;

    let left = cx - steps_w * 0.5;
    for galley in step_galleys {
        let h = galley.size().y;
        ui.painter().galley(Pos2::new(left, y), galley, step_color);
        y += h + 8.0;
    }
}

// ── 小工具 ─────────────────────────────────────────────────

/// 单行文字水平居中（top 为文字顶部）。
fn centered_line(ui: &Ui, cx: f32, top: f32, text: &str, size: f32, color: Color32) -> Rect {
    let galley =
        ui.painter()
            .layout_no_wrap(crate::i18n::tr_own(text), FontId::proportional(size), color);
    let pos = Pos2::new(cx - galley.size().x * 0.5, top);
    let rect = Rect::from_min_size(pos, galley.size());
    ui.painter().galley(pos, galley, color);
    rect
}

/// 国旗：Apple Color Emoji 的 CBDT 位图按单字符取，国旗是两枚区域指示符合成的字形，
/// 逐字符贴图拼不出旗帜，所以这里回退成 ISO 两字母国家码（保证不留空）。
fn paint_flag(ui: &Ui, pos: Pos2, flag: &str, code: &str, size: f32, color: Color32) {
    // 国旗是两个字 regional indicator 的 GSUB 连字，先让 Apple Color Emoji 按连字画。
    if emoji::paint_flag(ui, flag, pos.x, pos.y, size) {
        return;
    }
    let chars: Vec<char> = flag
        .chars()
        .filter(|ch| *ch != '\u{FE0F}' && *ch != '\u{200D}')
        .collect();
    if chars.len() == 1 && emoji::is_emoji(chars[0]) {
        emoji::paint_text(ui, pos, flag, size, color);
    } else {
        let label = code.to_uppercase();
        widgets::text(ui, Pos2::new(pos.x, pos.y + 1.0), &label, 11.0, color);
    }
}

/// 未输入号码（未识别到国家）时占住国旗槽位的空白国旗，颜色与占位文案一致。
fn paint_blank_flag(ui: &Ui, rect: Rect) {
    icons::paint(
        ui,
        Icon::Flag,
        Rect::from_center_size(
            Pos2::new(rect.left() + 20.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        theme::text_faint(),
    );
}

#[cfg(test)]
mod tests {
    use super::two_column_login;

    #[test]
    fn android_login_stays_single_column_without_qr() {
        assert!(!two_column_login(900.0, true), "Android 平板横屏也不出现二维码栏");
        assert!(!two_column_login(390.0, true));
        assert!(two_column_login(900.0, false), "桌面宽窗保留双栏二维码");
        assert!(!two_column_login(679.0, false), "桌面窄窗仍单栏");
    }
}
