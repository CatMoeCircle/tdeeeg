//! 隐私相关弹窗：封禁名单、两步验证、自动删除消息、账号保留。
//!
//! 窗口外壳一律走本模块的 modal_dialog（遮罩 black/40、圆角 16
//! 56pt 标题栏 + 32pt 关闭钮、p-5 内容、60pt 底部按钮条）；宽度按 Tailwind 换算（px 当 pt）：
//! 两步验证 / 自动删除是 max-w-md（448），封禁名单与账号保留用 max-w-lg（512）。
//!
//! 文案一律取真实语言包 key，中文兜底只是语言包缺省值。

use super::widgets::{
    choice_row, input_row, modal_dialog, paragraph, radio_choice, text_action, ttl_duration,
    ModalSpec, RED,
};
use crate::settings::{AutoDelete, BlockedUser, Settings};
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit, SettingsCommand};
use crate::ui::components::sticker;
use crate::ui::components::widgets;
use eframe::egui::{self, Align, FontId, Layout, Pos2, Rect, Sense, Ui, Vec2};

// ══════════════════════════════════════════════════════════════
// 弹窗内共用小件（两步验证弹窗的排版：居中标题 / 说明 / 下划线输入）
// ══════════════════════════════════════════════════════════════

/// 居中标题。
fn step_title(ui: &mut Ui, text: &str) {
    let width = ui.available_width();
    let mut job = egui::text::LayoutJob::simple(
        text.to_string(),
        FontId::proportional(18.0),
        theme::text_primary(),
        width,
    );
    job.halign = Align::Center;
    ui.add(egui::Label::new(job).wrap());
}

/// 居中说明段。
fn step_about(ui: &mut Ui, text: &str) {
    let width = ui.available_width();
    let mut job = egui::text::LayoutJob::simple(
        crate::i18n::tr_owned(text),
        FontId::proportional(14.0),
        theme::text_faint(),
        width,
    );
    job.halign = Align::Center;
    ui.add(egui::Label::new(job).wrap());
}

/// 步骤插图；TGS 缺失时用图标兜底。
fn step_art(ui: &mut Ui, path: &str, fallback: Icon) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 96.0), Sense::hover());
    let center = rect.center();
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_center_size(center, Vec2::splat(96.0)))
            .layout(Layout::top_down(Align::Center)),
    );
    if !sticker::asset(&mut child, path, 96.0) {
        ui.painter()
            .circle_filled(center, 40.0, theme::brand_softer());
        icons::paint(
            ui,
            fallback,
            Rect::from_center_size(center, Vec2::splat(40.0)),
            theme::brand(),
        );
    }
}

/// 下划线输入框（蓝色标签 + border-b-2 border-blue-500 输入 + 可选眼睛切换）。
fn underline_field(
    ui: &mut Ui,
    id: &str,
    label: &str,
    value: &mut String,
    secret: bool,
    show: Option<&mut bool>,
    hint: &str,
) -> bool {
    let width = ui.available_width();
    // 蓝色标签
    let (lrect, _) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(lrect.left(), lrect.top() + 2.0),
        label,
        14.0,
        theme::brand(),
    );
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::hover());
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(rect.left(), rect.bottom() - 2.0),
            Vec2::new(rect.width(), 2.0),
        ),
        0.0,
        theme::brand(),
    );
    let reveal = show.is_some();
    let field_w = rect.width() - if reveal { 34.0 } else { 0.0 };
    let inner = Rect::from_min_max(
        Pos2::new(rect.left(), rect.top() + 2.0),
        Pos2::new(rect.left() + field_w, rect.bottom() - 6.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("underline_field", id))
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let mut edit = egui::TextEdit::singleline(value)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::same(0))
        .hint_text(hint)
        .font(FontId::proportional(15.0))
        .desired_width(inner.width());
    if secret {
        let visible = show.as_deref().copied().unwrap_or(false);
        edit = edit.password(!visible);
    }
    let changed = child.add(edit).changed();
    if let Some(show) = show {
        // 密码框右侧眼睛切换（Lucide Eye / EyeOff）
        let btn = Rect::from_center_size(
            Pos2::new(rect.right() - 15.0, rect.center().y),
            Vec2::splat(28.0),
        );
        if kit::icon_button(
            ui,
            btn,
            id,
            if *show { Icon::EyeOff } else { Icon::Eye },
            theme::text_faint(),
        ) {
            *show = !*show;
        }
    }
    changed
}

/// 红色错误行。
fn error_line(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left(), rect.top() + 3.0),
        text,
        12.0,
        RED,
    );
}

/// 蓝色整宽主按钮。
fn primary_wide(ui: &mut Ui, label: &str) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
    let fill = if resp.hovered() {
        theme::brand_hover()
    } else {
        theme::brand()
    };
    ui.painter().rect_filled(rect, 12.0, fill);
    let g = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned(label),
        FontId::proportional(14.0),
        theme::on_brand(),
    );
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::on_brand(),
    );
    resp.clicked()
}

/// 蓝色居中文字链。
fn link_center(ui: &mut Ui, label: &str, height: f32) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    let color = if resp.hovered() {
        theme::brand_hover()
    } else {
        theme::brand()
    };
    let g = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned(label),
        FontId::proportional(14.0),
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
    resp.clicked()
}

/// 管理菜单行（图标 + 文案 [+ 次行]，hover 浅底）。返回是否点击。
fn menu_row(ui: &mut Ui, icon: Icon, title: &str, subtitle: &str) -> bool {
    let width = ui.available_width();
    // 左侧 20 图标（20 边距 + 20）+ 2；文字区自动换行，行高随内容增长。
    let text_max = (width - 42.0 - 12.0).max(60.0);
    let title_g = widgets::wrap_galley(ui, title, 14.0, theme::text_primary(), text_max);
    let sub_g = (!subtitle.is_empty())
        .then(|| widgets::wrap_galley(ui, subtitle, 12.0, theme::text_faint(), text_max));
    let text_h = title_g.size().y + sub_g.as_ref().map_or(0.0, |galley| 2.0 + galley.size().y);
    let height = (text_h + 22.0).max(if sub_g.is_some() { 56.0 } else { 44.0 });
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::list_hover());
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(
            Pos2::new(rect.left() + 20.0, rect.center().y),
            Vec2::splat(20.0),
        ),
        theme::text_faint(),
    );
    let top = rect.center().y - text_h * 0.5;
    widgets::paint_wrapped(
        ui,
        Pos2::new(rect.left() + 42.0, top),
        &title_g,
        theme::text_primary(),
    );
    if let Some(g) = &sub_g {
        widgets::paint_wrapped(
            ui,
            Pos2::new(rect.left() + 42.0, top + title_g.size().y + 2.0),
            g,
            theme::text_faint(),
        );
    }
    resp.clicked()
}

/// 管理菜单底部红色整行「停用密码」。返回是否点击。
fn menu_danger_row(ui: &mut Ui, title: &str) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::list_hover());
    }
    widgets::text(
        ui,
        Pos2::new(rect.left() + 4.0, rect.center().y - 8.0),
        title,
        14.0,
        RED,
    );
    resp.clicked()
}

// ══════════════════════════════════════════════════════════════
// 1) 拉黑联系人
// ══════════════════════════════════════════════════════════════

/// 封禁名单弹窗：max-w-lg（512）+ 顶部「输入 + Block user」一行 +
/// 1px 分隔线 + 列表（空态 / 每行 36pt 头像 + 名字 + @用户名 + 红色 Unblock）。
pub(super) fn blocked_modal(
    ui: &Ui,
    settings: &mut Settings,
) -> (bool, bool, Vec<SettingsCommand>) {
    let mut list: Vec<BlockedUser> = settings.privacy.blocked_users.clone();
    let mut input = settings.security_extra.blocked_input.clone();
    let mut dirty = false;
    let mut commands = Vec::new();
    let out = modal_dialog(
        ui,
        ModalSpec {
            id: "blocked_users",
            title: &crate::i18n::tr("BlockedUsers", "BlockedUsers"),
            with_back: false,
            width: 512.0,
            pad: 20.0,
            min_body: 0.0,
            divider: true,
        },
        |ui| {
            // flex items-center gap-2 —— 输入框 flex-1 + 主按钮 shrink-0
            if input_row(
                ui,
                &mut input,
                &crate::i18n::tr("SearchMembers", "搜索用户"),
                &crate::i18n::tr("BlockUser", "ReportSpamUser"),
            ) {
                let query = input.trim().to_string();
                if !query.is_empty() {
                    commands.push(SettingsCommand::SearchAndBlock(query));
                    input.clear();
                }
            }
            // border-t pt-3 space-y-1.5
            ui.add_space(12.0);
            kit::divider(ui);
            ui.add_space(12.0);

            if list.is_empty() {
                // text-sm text-gray-400 py-4 text-center
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::hover());
                let g = ui.painter().layout_no_wrap(
                    crate::i18n::tr("NoResult", "没有已屏蔽的用户"),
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
                // rounded-xl px-2 py-2，36pt 头像 + 名字 / 次行 + 红色 Unblock
                let mut remove: Option<usize> = None;
                for (idx, user) in list.iter().enumerate() {
                    let (row, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::hover());
                    avatars::paint_account(
                        ui,
                        Rect::from_center_size(
                            Pos2::new(row.left() + 26.0, row.center().y),
                            Vec2::splat(36.0),
                        ),
                        &user.name,
                        user.accent,
                        user.photo.as_ref(),
                        crate::ui::components::avatars::is_deleted_account_name(&user.name),
                        100,
                        false,
                        crate::tdlib::queue::Priority::Low,
                    );
                    widgets::text(
                        ui,
                        Pos2::new(row.left() + 52.0, row.center().y - 15.0),
                        &user.name,
                        14.0,
                        theme::text_primary(),
                    );
                    // 次行：@username，没有用户名时回落成 ID
                    let subtitle = if user.username.trim().is_empty() {
                        format!("ID: {}", user.id)
                    } else {
                        format!("@{}", user.username.trim_start_matches('@'))
                    };
                    widgets::text(
                        ui,
                        Pos2::new(row.left() + 52.0, row.center().y + 3.0),
                        &subtitle,
                        12.0,
                        theme::text_faint(),
                    );
                    if text_action(
                        ui,
                        row.right() - 4.0,
                        row.center().y,
                        &crate::i18n::tr("Unblock", "Unblock"),
                        RED,
                        idx,
                    ) {
                        remove = Some(idx);
                    }
                }
                if let Some(idx) = remove {
                    let user = list.remove(idx);
                    commands.push(SettingsCommand::UnblockSender(user));
                    dirty = true;
                }
            }
            false
        },
    );
    settings.security_extra.blocked_input = input;
    if list.len() != settings.privacy.blocked_users.len() || dirty {
        settings.privacy.blocked_users = list;
    }
    (out.closed, dirty, commands)
}

// ══════════════════════════════════════════════════════════════
// 2) 两步验证
// ══════════════════════════════════════════════════════════════

/// 两步验证弹窗的形态：
/// 未设置密码走「新建密码 → 密码提示」，已设置密码走「管理菜单 → 更改密码 / 恢复邮箱 / 停用」。
/// 这个弹窗没有底部按钮条，主按钮是内容里的整宽蓝按钮，这里照做。
pub(super) const TWO_STEP_SETUP: u8 = 0;
pub(super) const TWO_STEP_MENU: u8 = 1;
pub(super) const TWO_STEP_PASSWORD: u8 = 2;
pub(super) const TWO_STEP_HINT: u8 = 3;
pub(super) const TWO_STEP_EMAIL: u8 = 4;
pub(super) const TWO_STEP_CODE: u8 = 5;
/// 认证门禁：打开弹窗先验证当前密码（两步验证的 auth 步）。
pub(super) const TWO_STEP_AUTH: u8 = 6;

/// 步骤插图（五张 TGS，已拷进 assets/animations 并编入二进制）。
/// 密码步用密码猴（输入联动语义最接近），其余按 步骤对应关系取图。
const TGS_PASSWORD: &str = "assets/animations/AuthorizationStateWaitPassword.tgs";
const TGS_INTRO: &str = "assets/animations/TwoFactorSetupIntro.tgs";
const TGS_HINT: &str = "assets/animations/TwoFactorSetupHint.tgs";
const TGS_MAIL: &str = "assets/animations/TwoFactorSetupMail.tgs";
const TGS_CODE: &str = "assets/animations/TwoFactorSetupCode.tgs";
/// 自动删除横幅。
const TGS_AUTO_DELETE: &str = "assets/animations/AutoDelete.tgs";

/// 两步验证弹窗。返回（是否关闭，是否保存成功，页面提示文本，命令）。
/// 打开弹窗时落在哪一步。
///
/// 有密码 → **认证门禁**（先验证当前密码，通过后 App 写 `two_step_verified` 再进菜单）；
/// 没密码 → 直接新建密码。需要旧密码的步骤（改密码 / 提示 / 邮箱 / 验证码）在没认证时
/// 一律回落到认证门禁，避免从残留状态绕过门禁。
fn decide_step(saved_step: u8, has_password: bool, verified: &str) -> u8 {
    // 没有密码：只能走新建（越界 / 残留在别的步骤也硬拉回来）。
    if !has_password {
        return TWO_STEP_SETUP;
    }
    // 有密码但本次还没验证过：一律先过认证门禁（每次打开都从 auth 开始）。
    if verified.is_empty() {
        return TWO_STEP_AUTH;
    }
    // 已认证：保留分步流程里的当前步骤；认证 / 新建步本身则落到管理菜单。
    match saved_step {
        TWO_STEP_PASSWORD | TWO_STEP_HINT | TWO_STEP_EMAIL | TWO_STEP_CODE => saved_step,
        _ => TWO_STEP_MENU,
    }
}

pub(super) fn two_step_modal(
    ui: &Ui,
    settings: &mut Settings,
) -> (bool, bool, Option<String>, Vec<SettingsCommand>) {
    let has_password = settings.privacy.two_step;
    // 认证门禁通过后记住的密码：改密码 / 改邮箱 / 停用都要把它当 old 传给 TDLib。
    let verified = settings.security_extra.two_step_verified.clone();
    let mut step = decide_step(
        settings.security_extra.two_step_step,
        has_password,
        &verified,
    );
    let mut current = settings.security_extra.two_step_current.clone();
    let mut password = settings.security_extra.two_step_password.clone();
    let mut confirm = settings.security_extra.two_step_confirm.clone();
    let mut hint = settings.security_extra.two_step_hint.clone();
    let mut email = settings.security_extra.two_step_email.clone();
    let mut code = settings.security_extra.two_step_code.clone();
    let mut show = settings.security_extra.two_step_show;
    let mut error = settings.security_extra.two_step_error.clone();
    let mut commands = Vec::new();
    let mut saved = false;
    let mut msg: Option<String> = None;

    let title = match step {
        TWO_STEP_SETUP => crate::i18n::tr(
            "TwoStepVerificationSetPassword",
            "EditAdminTransferSetPassword",
        ),
        TWO_STEP_PASSWORD => crate::i18n::tr("ChangePassword", "ChangePassword"),
        TWO_STEP_HINT => crate::i18n::tr("PasswordHint", "PasswordHint"),
        TWO_STEP_EMAIL => crate::i18n::tr("RecoveryEmailTitle", "恢复邮箱"),
        TWO_STEP_CODE => crate::i18n::tr("VerificationCode", "PasswordCode"),
        _ => crate::i18n::tr("TwoStepVerification", "TwoStepVerification"),
    };
    let with_back = matches!(
        step,
        TWO_STEP_PASSWORD | TWO_STEP_HINT | TWO_STEP_EMAIL | TWO_STEP_CODE
    );

    // 本帧的用户动作，全部在内容里收集，弹窗外壳只负责画。
    let mut act_next = false;
    let mut act_skip = false;
    let mut act_change_password = false;
    let mut act_change_email = false;
    let mut act_disable = false;
    let mut act_resend = false;

    let out = modal_dialog(
        ui,
        ModalSpec {
            id: "two_step",
            title: &title,
            with_back,
            width: 448.0,
            pad: 24.0,
            // 分步流程内容垂直方向偏长，设置最小正文高度保持卡片舒展。
            min_body: 440.0,
            divider: true,
        },
        |ui| {
            match step {
                TWO_STEP_AUTH => {
                    // 认证门禁（36-70 的 auth 步）：先验证当前密码
                    // 通过后 App 写入 two_step_verified，下一帧自动进管理菜单。
                    step_art(ui, TGS_PASSWORD, Icon::KeyRound);
                    ui.add_space(8.0);
                    step_title(
                        ui,
                        &crate::i18n::tr("YourPasswordHeader", "YourPasswordHeader"),
                    );
                    ui.add_space(6.0);
                    step_about(
                        ui,
                        &crate::i18n::tr_owned("own.settings-account.your_account_is_protected_with_two_step_verification_please_ente"),
                    );
                    ui.add_space(20.0);
                    underline_field(
                        ui,
                        "ts_auth",
                        &crate::i18n::tr("EnterPassword", "EnterPassword"),
                        &mut current,
                        true,
                        Some(&mut show),
                        &crate::i18n::tr("EnterPassword", "EnterPassword"),
                    );
                    if !settings.security_extra.two_step_hint.trim().is_empty() {
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!(
                                    "{}: {}",
                                    crate::i18n::tr("PasswordHint", "PasswordHint"),
                                    settings.security_extra.two_step_hint.trim()
                                ))
                                .size(12.5)
                                .color(theme::text_muted()),
                            )
                            .wrap(),
                        );
                    }
                    if !error.is_empty() {
                        ui.add_space(10.0);
                        error_line(ui, &error);
                    }
                    ui.add_space(16.0);
                    act_next = primary_wide(ui, &crate::i18n::tr("Continue", "Continue"));
                }
                TWO_STEP_SETUP | TWO_STEP_PASSWORD => {
                    let changing = step == TWO_STEP_PASSWORD;
                    step_art(ui, TGS_PASSWORD, Icon::KeyRound);
                    ui.add_space(8.0);
                    step_title(
                        ui,
                        &if changing {
                            crate::i18n::tr("ChangePassword", "ChangePassword")
                        } else {
                            crate::i18n::tr(
                                "TwoStepVerificationSetPassword",
                                "EditAdminTransferSetPassword",
                            )
                        },
                    );
                    ui.add_space(6.0);
                    step_about(
                        ui,
                        &crate::i18n::tr(
                            "SetAdditionalPasswordInfo",
                            "您可以设置一个密码，登录新设备时除短信验证码外还需要输入这个密码。",
                        ),
                    );
                    ui.add_space(20.0);
                    // 旧密码已经在认证门禁里验证过（change-password 步只问新密码两次）。
                    underline_field(
                        ui,
                        "ts_pw1",
                        &crate::i18n::tr("PleaseEnterFirstPassword", "PleaseEnterFirstPassword"),
                        &mut password,
                        true,
                        if changing { None } else { Some(&mut show) },
                        &crate::i18n::tr("PleaseEnterFirstPassword", "PleaseEnterFirstPassword"),
                    );
                    ui.add_space(14.0);
                    underline_field(
                        ui,
                        "ts_pw2",
                        &crate::i18n::tr("PleaseReEnterPassword", "PleaseReEnterPassword"),
                        &mut confirm,
                        true,
                        None,
                        &crate::i18n::tr("PleaseReEnterPassword", "PleaseReEnterPassword"),
                    );
                    if !error.is_empty() {
                        ui.add_space(10.0);
                        error_line(ui, &error);
                    }
                    ui.add_space(16.0);
                    act_next = primary_wide(ui, &crate::i18n::tr("Next", "Next"));
                }
                TWO_STEP_HINT => {
                    step_art(ui, TGS_HINT, Icon::KeyRound);
                    ui.add_space(8.0);
                    step_title(ui, &crate::i18n::tr("PasswordHint", "PasswordHint"));
                    ui.add_space(6.0);
                    step_about(
                        ui,
                        &crate::i18n::tr(
                            "PasswordHintText",
                            "为您的密码创建一个提示，忘记密码时可以回想起来。",
                        ),
                    );
                    ui.add_space(20.0);
                    underline_field(
                        ui,
                        "ts_hint",
                        &crate::i18n::tr("PasswordHint", "PasswordHint"),
                        &mut hint,
                        false,
                        None,
                        &crate::i18n::tr("PasswordHintPlaceholder", "PasswordHintPlaceholder"),
                    );
                    if !error.is_empty() {
                        ui.add_space(10.0);
                        error_line(ui, &error);
                    }
                    ui.add_space(16.0);
                    act_next = primary_wide(ui, &crate::i18n::tr("Next", "Next"));
                    ui.add_space(6.0);
                    // skipHint：蓝色文字链「跳过」
                    act_skip =
                        link_center(ui, &crate::i18n::tr("YourEmailSkip", "YourEmailSkip"), 26.0);
                }
                TWO_STEP_EMAIL => {
                    step_art(ui, TGS_MAIL, Icon::Mail);
                    ui.add_space(8.0);
                    step_title(
                        ui,
                        &if email.trim().is_empty() {
                            crate::i18n::tr("RecoveryEmailTitle", "恢复邮箱")
                        } else {
                            crate::i18n::tr("ChangeRecoveryEmail", "更改恢复邮箱")
                        },
                    );
                    ui.add_space(6.0);
                    step_about(
                        ui,
                        &crate::i18n::tr(
                            "RecoveryEmailSubtitle",
                            "您可以设置一个恢复邮箱，以便在忘记密码时重设密码并找回帐号。",
                        ),
                    );
                    ui.add_space(20.0);
                    underline_field(
                        ui,
                        "ts_email",
                        &crate::i18n::tr("RecoveryEmail", "恢复邮箱"),
                        &mut email,
                        false,
                        None,
                        &crate::i18n::tr("PaymentShippingEmailPlaceholder", "邮箱"),
                    );
                    if !error.is_empty() {
                        ui.add_space(10.0);
                        error_line(ui, &error);
                    }
                    ui.add_space(16.0);
                    act_next = primary_wide(ui, &crate::i18n::tr("Save", "Save"));
                }
                TWO_STEP_CODE => {
                    // email-code 步：TwoFactorSetupCode 插图 + 验证码输入 + 重新发送
                    step_art(ui, TGS_CODE, Icon::Mail);
                    ui.add_space(8.0);
                    step_title(ui, &crate::i18n::tr("VerificationCode", "PasswordCode"));
                    ui.add_space(6.0);
                    step_about(
                        ui,
                        &crate::i18n::tr(
                            "EmailPasswordConfirmText2",
                            "要完成两步验证设置，请查看您的邮箱（别忘了垃圾邮件文件夹）并输入我们刚刚发送给您的验证码。",
                        ),
                    );
                    ui.add_space(20.0);
                    underline_field(
                        ui,
                        "ts_code",
                        &crate::i18n::tr("Code", "PasswordCode"),
                        &mut code,
                        false,
                        None,
                        &crate::i18n::tr("Code", "PasswordCode"),
                    );
                    if !error.is_empty() {
                        ui.add_space(10.0);
                        error_line(ui, &error);
                    }
                    ui.add_space(16.0);
                    act_next = primary_wide(ui, &crate::i18n::tr("Confirm", "Confirm"));
                    ui.add_space(6.0);
                    act_resend =
                        link_center(ui, &crate::i18n::tr("ResendCode", "ResendCode"), 26.0);
                }
                _ => {
                    // 管理菜单：动画说明 + 三行操作
                    step_art(ui, TGS_INTRO, Icon::KeyRound);
                    ui.add_space(8.0);
                    step_about(
                        ui,
                        &crate::i18n::tr(
                            "EnabledPasswordText",
                            "您已启用两步验证。登录 Telegram 帐号时，除短信验证码外还需要输入您设置的密码。",
                        ),
                    );
                    ui.add_space(16.0);
                    kit::divider(ui);
                    act_change_password = menu_row(
                        ui,
                        Icon::KeyRound,
                        &crate::i18n::tr("ChangePassword", "ChangePassword"),
                        "",
                    );
                    kit::divider(ui);
                    let mail_title = if email.trim().is_empty() {
                        crate::i18n::tr("RecoveryEmailTitle", "恢复邮箱")
                    } else {
                        crate::i18n::tr("ChangeRecoveryEmail", "更改恢复邮箱")
                    };
                    act_change_email = menu_row(ui, Icon::Mail, &mail_title, email.trim());
                    kit::divider(ui);
                    ui.add_space(8.0);
                    act_disable = menu_danger_row(
                        ui,
                        &crate::i18n::tr("TurnPasswordOff", "TurnPasswordOffQuestionTitle"),
                    );
                }
            }
            false
        },
    );

    // ── 菜单导航 ──
    if act_change_password {
        step = TWO_STEP_PASSWORD;
        error.clear();
        current.clear();
        password.clear();
        confirm.clear();
        show = false;
    }
    if act_change_email {
        step = TWO_STEP_EMAIL;
        error.clear();
    }
    if act_disable {
        commands.push(SettingsCommand::SetTwoStepPassword {
            old: verified.clone(),
            new: String::new(),
            hint: String::new(),
            email: String::new(),
            remove: true,
        });
        settings.privacy.two_step = false;
        saved = true;
        msg = Some(crate::i18n::tr(
            "TurnPasswordOffQuestion",
            "TurnPasswordOffQuestion",
        ));
    }

    // ── 主按钮：校验 + 推进──
    if act_next {
        match step {
            TWO_STEP_AUTH => {
                if current.trim().is_empty() {
                    // 这里要「错误文案」，不能复用 EnterPassword（那是输入框 label，包里是「输入密码」）。
                    error = crate::i18n::tr_owned(
                        "own.settings-account.please_enter_your_current_password",
                    );
                } else {
                    // 认证门禁：App 用 getRecoveryEmailAddress(password) 校验（一请求）。
                    error.clear();
                    commands.push(SettingsCommand::VerifyTwoStepPassword {
                        password: current.clone(),
                    });
                }
            }
            TWO_STEP_SETUP | TWO_STEP_PASSWORD => {
                let changing = step == TWO_STEP_PASSWORD;
                if changing && current.is_empty() {
                    error = crate::i18n::tr(
                        "EnterPassword",
                        "own.settings-account.please_enter_your_current_password",
                    );
                } else if password.is_empty() {
                    error = crate::i18n::tr("PleaseEnterFirstPassword", "PleaseEnterFirstPassword");
                } else if confirm.is_empty() {
                    error = crate::i18n::tr("PleaseReEnterPassword", "PleaseReEnterPassword");
                } else if password != confirm {
                    error = crate::i18n::tr("PasswordDoNotMatch", "PasswordDoNotMatch");
                } else {
                    error.clear();
                    step = TWO_STEP_HINT;
                }
            }
            TWO_STEP_HINT => {
                if !hint.trim().is_empty() && hint.trim() == password.trim() {
                    // 提示不能与密码相同
                    error = crate::i18n::tr("PasswordAsHintError", "提示必须与密码不同");
                } else {
                    commands.push(SettingsCommand::SetTwoStepPassword {
                        old: verified.clone(),
                        new: password.clone(),
                        hint: hint.trim().to_string(),
                        email: String::new(),
                        remove: false,
                    });
                    settings.privacy.two_step = true;
                    current.clear();
                    password.clear();
                    confirm.clear();
                    error.clear();
                    step = TWO_STEP_MENU;
                    saved = true;
                    msg = Some(crate::i18n::tr(
                        "TwoStepVerificationPasswordSet",
                        "TwoStepVerificationPasswordSet",
                    ));
                }
            }
            TWO_STEP_EMAIL => {
                let mail = email.trim().to_string();
                if mail.is_empty() {
                    error = crate::i18n::tr("PaymentShippingEmailPlaceholder", "请输入邮箱");
                } else {
                    // submitEmail：setRecoveryEmailAddress 成功后服务端下发验证码邮件
                    // 进入独立的「输入验证码」步（不再是随 setPassword 一起提交）。
                    commands.push(SettingsCommand::SetRecoveryEmailAddress {
                        password: verified.clone(),
                        email: mail,
                    });
                    error.clear();
                    code.clear();
                    step = TWO_STEP_CODE;
                }
            }
            TWO_STEP_CODE => {
                let value = code.trim().to_string();
                if value.is_empty() {
                    error = crate::i18n::tr("Code", "PasswordCode");
                } else {
                    // submitCode：checkRecoveryEmailAddressCode 成功后回管理菜单。
                    commands.push(SettingsCommand::CheckRecoveryEmailAddressCode(value));
                    error.clear();
                    step = TWO_STEP_MENU;
                    saved = true;
                    msg = Some(crate::i18n::tr("RecoveryEmail", "恢复邮箱已更新"));
                }
            }
            _ => {}
        }
    }

    // ── 跳过密码提示（skipHint：hint 置空后照样提交）──
    if act_skip && step == TWO_STEP_HINT {
        hint.clear();
        commands.push(SettingsCommand::SetTwoStepPassword {
            old: verified.clone(),
            new: password.clone(),
            hint: String::new(),
            email: String::new(),
            remove: false,
        });
        settings.privacy.two_step = true;
        current.clear();
        password.clear();
        confirm.clear();
        error.clear();
        step = TWO_STEP_MENU;
        saved = true;
    }

    // ── 重新发送验证码──
    if act_resend && step == TWO_STEP_CODE {
        commands.push(SettingsCommand::SetRecoveryEmailAddress {
            password: verified.clone(),
            email: email.trim().to_string(),
        });
        msg = Some(crate::i18n::tr("ResendCode", "已重新发送验证码"));
    }

    // ── 返回钮：onBack（退一步，不关弹窗）──
    let mut close = out.closed;
    if out.back {
        step = match step {
            TWO_STEP_HINT => TWO_STEP_PASSWORD,
            TWO_STEP_CODE => TWO_STEP_EMAIL,
            _ => TWO_STEP_MENU,
        };
        password.clear();
        confirm.clear();
        error.clear();
        close = false;
    }

    settings.security_extra.two_step_step = step;
    settings.security_extra.two_step_current = current;
    settings.security_extra.two_step_password = password;
    settings.security_extra.two_step_confirm = confirm;
    settings.security_extra.two_step_hint = hint;
    settings.security_extra.two_step_email = email;
    settings.security_extra.two_step_code = code;
    settings.security_extra.two_step_show = show;
    settings.security_extra.two_step_error = error;
    (close, saved, msg, commands)
}

// ══════════════════════════════════════════════════════════════
// 3) 自动删除消息
// ══════════════════════════════════════════════════════════════

/// 动画横幅（bg-gray-100 px-6 py-6 的 112pt 动画区 + 底部 1px 线，贴卡片边不内缩）。
fn auto_delete_banner(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 148.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 0.0, theme::segmented_track());
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(rect.left(), rect.bottom() - 1.0),
            Vec2::new(rect.width(), 1.0),
        ),
        0.0,
        theme::divider(),
    );
    let center = rect.center();
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_center_size(center, Vec2::splat(112.0)))
            .layout(Layout::top_down(Align::Center)),
    );
    if !sticker::asset(&mut child, TGS_AUTO_DELETE, 112.0) {
        ui.painter()
            .circle_filled(center, 44.0, theme::brand_softer());
        icons::paint(
            ui,
            Icon::RotateCcw,
            Rect::from_center_size(center, Vec2::splat(44.0)),
            theme::brand(),
        );
    }
}

/// 秒数 → 「1 天 / 1 周 / 1 个月」短语（Locale.FormatTtl 的 Days/Weeks/Months 单数档）。
fn ttl_phrase(seconds: i32) -> String {
    match seconds {
        // 语言包保留六种复数形态，按当前语言规则取 count=1 的形态。
        86_400 => crate::i18n::tr_plural("Days", "own.common.1_day", 1),
        604_800 => crate::i18n::tr_plural("Weeks", "own.legacy.1_week", 1),
        2_592_000 => crate::i18n::tr_plural("Months", "own.common.1_month", 1),
        _ => ttl_duration((seconds / 86_400).max(1) as u32),
    }
}

/// 自动删除弹窗：max-w-md（448）+ 顶部返回/关闭/标题 + 动画横幅 + 预设单选 + 自定义。
pub(super) fn auto_delete_modal(
    ui: &Ui,
    settings: &mut Settings,
) -> (bool, bool, Vec<SettingsCommand>) {
    let mut choice = if settings.security_extra.auto_delete_custom {
        4
    } else {
        settings.privacy.auto_delete.index()
    };
    let mut days = settings.security_extra.custom_days;
    let mut hours = settings.security_extra.custom_hours;
    let mut minutes = settings.security_extra.custom_minutes;
    // selectPreset：点预设即保存并关窗；自定义由整宽「保存」提交。
    let mut preset_pick: Option<usize> = None;
    let mut custom_commit = false;
    let mut error = String::new();
    // presetOptions：关闭 / 1 天 / 1 周 / 1 个月（30 天）
    let presets = [0, 86_400, 604_800, 2_592_000];
    let labels = [
        crate::i18n::tr("ShortMessageLifetimeForever", "Close"),
        ttl_phrase(86_400),
        ttl_phrase(604_800),
        ttl_phrase(2_592_000),
        crate::i18n::tr("SetCustomTime", "SetCustomTime"),
    ];

    let out = modal_dialog(
        ui,
        ModalSpec {
            id: "auto_delete",
            title: &crate::i18n::tr("AutoDeleteMessages", "AutoDeleteMessages"),
            with_back: false,
            width: 448.0,
            pad: 0.0,
            // 这个弹窗的内容本来就顶到 85vh 上限（那就是它该有的高度），不要再设下限：
            // 一旦下限超过 body 上限，ScrollArea 会裁掉内容并长出一条滚动条。
            min_body: 0.0,
            divider: true,
        },
        |ui| {
            auto_delete_banner(ui);
            ui.add_space(16.0);
            // px-5 py-4 的内容块
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 20,
                    right: 20,
                    top: 0,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.0;
                    // text-sm font-medium text-blue-500（Self-destruct timer）
                    widgets::text(
                        ui,
                        ui.cursor().min,
                        &crate::i18n::tr("MessageLifetime", "自毁定时器"),
                        14.0,
                        theme::brand(),
                    );
                    ui.add_space(24.0);
                    for (idx, label) in labels.iter().enumerate() {
                        if radio_choice(ui, label, choice == idx) {
                            choice = idx;
                            if idx < 4 {
                                preset_pick = Some(idx);
                            }
                        }
                        kit::divider(ui);
                    }
                    if choice == 4 {
                        ui.add_space(12.0);
                        // customFields：天 / 小时 / 分钟 三个等宽数字框 + 小标签
                        let total_w = ui.available_width();
                        let col_w = (total_w - 16.0) / 3.0;
                        let (row, _) =
                            ui.allocate_exact_size(Vec2::new(total_w, 58.0), Sense::hover());
                        // 复数条目的基键值带数量占位符（`{0} 天`）；这里只要单位标签。
                        let units = [
                            ("Days", "SecretChatTimerDays"),
                            ("Hours", "SecretChatTimerHours"),
                            ("Minutes", "own.common.minutes"),
                        ]
                        .map(|(key, own)| {
                            crate::i18n::tr(key, own)
                                .replace("{0}", "")
                                .replace("{n}", "")
                                .trim()
                                .to_owned()
                        });
                        for (i, unit) in units.iter().enumerate() {
                            let x = row.left() + i as f32 * (col_w + 8.0);
                            let label = unit.replace("{0}", "").trim().to_string();
                            widgets::text(
                                ui,
                                Pos2::new(x + col_w * 0.5 - 12.0, row.top()),
                                &label,
                                12.0,
                                theme::text_faint(),
                            );
                        }
                        let mut field_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(Rect::from_min_size(
                                    Pos2::new(row.left(), row.top() + 20.0),
                                    Vec2::new(total_w, 36.0),
                                ))
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        field_ui.spacing_mut().item_spacing.x = 8.0;
                        let _ = kit::number_field(&mut field_ui, &mut days, col_w, 1.0);
                        let _ = kit::number_field(&mut field_ui, &mut hours, col_w, 1.0);
                        let _ = kit::number_field(&mut field_ui, &mut minutes, col_w, 1.0);
                        ui.add_space(12.0);
                        let seconds = days * 86_400 + hours * 3600 + minutes * 60;
                        if seconds == 0 {
                            error = crate::i18n::tr(
                                "AutoDeleteConfirmMessage",
                                "own.common.time_must_be_greater_than_0",
                            );
                        } else if seconds > 365 * 86_400 {
                            error = crate::i18n::tr("SetCustomTime", "SetCustomTime");
                        }
                        if !error.is_empty() {
                            error_line(ui, &error);
                            ui.add_space(6.0);
                        }
                        if primary_wide(ui, &crate::i18n::tr("Save", "Save")) && error.is_empty() {
                            custom_commit = true;
                        }
                        ui.add_space(10.0);
                    }
                    ui.add_space(10.0);
                    paragraph(
                        ui,
                        &crate::i18n::tr(
                            "GlobalAutoDeleteInfo",
                            "如果启用，您发起的聊天中的所有新消息将在发送后的某个时间点自动删除。",
                        )
                        .replace("**", ""),
                    );
                });
            false
        },
    );

    let mut saved = false;
    let mut commands = Vec::new();
    let mut close = out.closed;
    if let Some(idx) = preset_pick {
        settings.privacy.auto_delete = AutoDelete::from_index(idx);
        settings.security_extra.auto_delete_custom = false;
        commands.push(SettingsCommand::SetDefaultAutoDelete(presets[idx]));
        saved = true;
        close = true;
    } else if custom_commit {
        settings.security_extra.auto_delete_custom = true;
        settings.security_extra.custom_days = days;
        settings.security_extra.custom_hours = hours;
        settings.security_extra.custom_minutes = minutes;
        commands.push(SettingsCommand::SetDefaultAutoDelete(
            (days * 86_400 + hours * 3600 + minutes * 60) as i32,
        ));
        saved = true;
        close = true;
    }
    (close, saved, commands)
}

// ══════════════════════════════════════════════════════════════
// 4) 账号自动删除
// ══════════════════════════════════════════════════════════════

/// 账号保留弹窗：max-w-lg（512）+ 说明 + 5 个圆角选项行（选中蓝框 + Check）。
pub(super) fn account_ttl_modal(
    ui: &Ui,
    settings: &mut Settings,
) -> (bool, bool, Vec<SettingsCommand>) {
    let mut days = settings.security_extra.account_ttl_days;
    let mut pick: Option<u32> = None;
    let out = modal_dialog(
        ui,
        ModalSpec {
            id: "account_ttl",
            title: &crate::i18n::tr("DeleteMyAccount", "DeleteMyAccount"),
            with_back: false,
            width: 512.0,
            pad: 20.0,
            min_body: 0.0,
            divider: true,
        },
        |ui| {
            // text-xs text-gray-400 mb-2
            paragraph(
                ui,
                &crate::i18n::tr(
                    "DeleteAccountHelp",
                    "如果您在此期间内未曾上线，您的帐号连同所有消息和联系人都会被删除。",
                ),
            );
            ui.add_space(12.0);
            // rounded-xl border px-4 py-2.5，选中态蓝框 + 右侧 Check
            for option in [30u32, 90, 180, 365, 730] {
                if choice_row(ui, &ttl_duration(option), days == option) {
                    pick = Some(option);
                }
                ui.add_space(6.0);
            }
            false
        },
    );
    let mut saved = false;
    let mut commands = Vec::new();
    if let Some(option) = pick {
        days = option;
        commands.push(SettingsCommand::SetAccountTtl(option));
        saved = true;
    }
    if saved {
        settings.security_extra.account_ttl_days = days;
    }
    (out.closed, saved, commands)
}
