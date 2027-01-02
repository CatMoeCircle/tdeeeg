//! 高级（系统）页：连接设置只读卡片、账户卡片与退出登录确认、后台运行效率模式、
//! 关于（版本行 / 数据中心 / API 凭据）。

use crate::settings::Settings;
use crate::theme;
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::components::widgets;
use eframe::egui::{Align, FontId, Layout, Pos2, Rect, Sense, Ui, Vec2};

use super::common::{card_frame_pad, ensure_seeded, paragraph, section_sep};

// ── 高级（系统）─────────────────────────────────────────────

fn advanced_logout_confirm_id() -> eframe::egui::Id {
    eframe::egui::Id::unique("settings_net_advanced_logout_confirm")
}

fn advanced_delete_confirm_id() -> eframe::egui::Id {
    eframe::egui::Id::unique("settings_net_advanced_delete_account_confirm")
}

/// Android 系统返回键：高级页的退出登录 / 删除账户确认弹窗是否打开。
pub fn advanced_dialog_open(ctx: &eframe::egui::Context) -> bool {
    ctx.data(|data| {
        data.get_temp::<bool>(advanced_logout_confirm_id())
            .unwrap_or(false)
            || data
                .get_temp::<Option<String>>(advanced_delete_confirm_id())
                .flatten()
                .is_some()
    })
}

/// 收起高级页的确认弹窗；返回是否消费了一次返回。
pub fn dismiss_advanced_dialog(ctx: &eframe::egui::Context) -> bool {
    if !advanced_dialog_open(ctx) {
        return false;
    }
    ctx.data_mut(|data| {
        data.insert_temp(advanced_logout_confirm_id(), false);
        data.insert_temp(advanced_delete_confirm_id(), Option::<String>::None);
    });
    true
}

/// 更新通道行：左侧「更新通道」标题，右侧下拉（releases 正式版 / rc 含预发布）。
/// 两个词是通道名，不翻译。返回是否切换了通道。
fn update_channel_row(ui: &mut Ui, update_rc: &mut bool) -> bool {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 54.0), Sense::hover());
    // 与同卡片开关行同一左边距（toggle_row_fixed 的 12pt）。
    widgets::text(
        ui,
        Pos2::new(rect.left() + 12.0, rect.center().y - 8.0),
        "own.common.update_channel",
        14.0,
        theme::text_primary(),
    );
    let combo_w = 150.0;
    let combo_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 12.0 - combo_w * 0.5, rect.center().y),
        Vec2::new(combo_w, 30.0),
    );
    let current = usize::from(*update_rc);
    let mut child = ui.new_child(
        eframe::egui::UiBuilder::new()
            .max_rect(combo_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let picked = kit::select_outline(
        &mut child,
        "update_channel",
        combo_w,
        &[("releases", true), ("rc", true)],
        Some(current),
    );
    match picked {
        Some(index) => {
            let next = index == 1;
            if next != *update_rc {
                *update_rc = next;
                true
            } else {
                false
            }
        }
        None => false,
    }
}

/// 关于页的版本行（appName vX · arch | TDLib Y， 居中一排）。
fn version_row(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 68.0), Sense::hover());
    let app = format!(
        "TDEEG v{} · {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH
    );
    let tdlib = format!("TDLib {}", env!("TD_SCHEMA_VERSION"));
    let ga = ui.painter().layout_no_wrap(
        app.to_owned(),
        FontId::proportional(14.0),
        theme::text_primary(),
    );
    let gb = ui.painter().layout_no_wrap(
        tdlib.to_owned(),
        FontId::proportional(14.0),
        theme::text_primary(),
    );
    let sep = 24.0_f32;
    let total = ga.size().x + sep * 2.0 + gb.size().x + 1.0;
    let mut x = rect.center().x - total * 0.5;
    let y = rect.center().y;
    ui.painter().galley(
        Pos2::new(x, y - ga.size().y * 0.5),
        ga.clone(),
        theme::text_primary(),
    );
    x += ga.size().x + sep;
    let bar = Rect::from_min_size(Pos2::new(x, y - 9.0), Vec2::new(1.0, 18.0));
    ui.painter().rect_filled(bar, 0.0, theme::divider());
    x += 1.0 + sep;
    ui.painter().galley(
        Pos2::new(x, y - gb.size().y * 0.5),
        gb,
        theme::text_primary(),
    );
}

/// 高级页「账户」区块需要的一条账户数据（由 App 组装，页面只绘制）。
///
/// 账户注册表 + 头像都属于 App 的状态，不由页面自己猜，所以由调用方传进来。
pub struct AdvancedAccount {
    /// 注册表 id（切账户用）。
    pub id: String,
    pub name: String,
    /// 副标题：@username / ID: <tg_id> / 手机号 / 点击登录（见 `AccountEntry::subtitle`）。
    pub subtitle: String,
    pub accent: u8,
    pub logged_in: bool,
    pub active: bool,
    /// 能否从本机删除：未登录的非当前账户才画删除入口（判定在 App 层统一给出，见 V1）。
    pub can_remove: bool,
    pub photo: Option<crate::store::models::AvatarPhoto>,
}

pub fn advanced_page(
    ui: &mut Ui,
    settings: &mut Settings,
    accounts: &[AdvancedAccount],
    update_checking: bool,
) -> PageOutcome {
    ensure_seeded(settings);
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;
    let mut open_login = false;
    let mut commands = Vec::new();
    let mut switch_to: Option<String> = None;
    let logout_id = advanced_logout_confirm_id();
    let mut logout_open = ui.data_mut(|data| data.get_temp::<bool>(logout_id).unwrap_or(false));
    // 「删除未登录账户」确认弹窗的目标：寄存到 egui ctx 跨帧保留（同退出登录确认）。
    let delete_confirm_id = advanced_delete_confirm_id();
    let mut delete_target = ui
        .data_mut(|data| data.get_temp::<Option<String>>(delete_confirm_id))
        .flatten();

    out.back = kit::page_scaffold(ui, "PrivacyAdvanced", |ui| {
        // ── 连接设置（只读）──
        kit::section_header(ui, "连接设置");
        ui.add_space(8.0);
        paragraph(
            ui,
            "own.common.active_connection_parameters_read_only_to_change_them_use_the_se",
            12.0,
            theme::text_faint(),
        );
        ui.add_space(20.0);
        kit::switch_card_readonly(
            ui,
            "own.common.use_test_data_center",
            "own.common.connect_to_telegram_test_servers",
            settings.advanced.test_dc,
            Vec2::new(44.0, 24.0),
        );
        ui.add_space(12.0);
        kit::switch_card_readonly(
            ui,
            "own.common.custom_api_id_hash",
            if settings.net_extra.custom_api {
                "own.common.custom_credentials_enabled"
            } else {
                "own.common.using_built_in_default_credentials"
            },
            settings.net_extra.custom_api,
            Vec2::new(44.0, 24.0),
        );
        section_sep(ui);

        // ── 账户 ──
        kit::section_header(ui, "own.common.accounts");
        ui.add_space(8.0);
        paragraph(
            ui,
            "own.common.sign_in_to_multiple_accounts_and_switch_between_them",
            12.0,
            theme::text_faint(),
        );
        ui.add_space(20.0);
        // 逐行列出**所有**账户。
        // 头像走 avatars::paint：本地有头像文件就画真图，没有才回退 accent 渐变首字母。
        for account in accounts {
            card_frame_pad(ui, false, 12, |ui| {
                // 整行一个点击区：非当前账户点哪里都能切过去；当前账户行只保留 hover
                // （不注册点击，避免误触切换）。行内按钮在点击区之后创建，命中优先于整行。
                let (row_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
                let row_id = ui
                    .scope_id()
                    .with(("advanced_account_row", account.id.as_str()));
                let row = if account.active {
                    ui.interact(row_rect, row_id, Sense::hover())
                } else {
                    ui.interact(row_rect, row_id, Sense::click())
                };
                // 行内容（头像 / 文字）自己占了 hover 区，用 contains_pointer 判整行高亮；
                // 行内按钮后注册、命中优先，因此点按钮不会触发整行切换（同资料页指示器做法）。
                if !account.active && row.contains_pointer() {
                    ui.painter().rect_filled(row_rect, 8.0, theme::list_hover());
                }
                ui.scope_builder(eframe::egui::UiBuilder::new().max_rect(row_rect), |ui| {
                    ui.horizontal(|ui| {
                        let (arect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                        let painted = crate::ui::components::avatars::paint(
                            ui,
                            arect,
                            &account.name,
                            account.accent,
                            account.photo.as_ref(),
                            100,
                            false,
                            crate::tdlib::queue::Priority::High,
                        );
                        if !painted {
                            widgets::avatar(ui, arect, &account.name, account.accent, 100, false);
                        }
                        ui.add_space(12.0);
                        let (trect, _) = ui.allocate_exact_size(
                            Vec2::new((ui.available_width() - 110.0).max(120.0), 40.0),
                            Sense::hover(),
                        );
                        widgets::text(
                            ui,
                            Pos2::new(trect.left(), trect.top() + 2.0),
                            &account.name,
                            14.0,
                            theme::text_primary(),
                        );
                        if account.active {
                            let nw = ui
                                .painter()
                                .layout_no_wrap(
                                    account.name.clone(),
                                    FontId::proportional(14.0),
                                    theme::text_primary(),
                                )
                                .size()
                                .x;
                            widgets::text(
                                ui,
                                Pos2::new(trect.left() + nw + 6.0, trect.top() + 2.0),
                                "(当前)",
                                12.0,
                                theme::brand(),
                            );
                        }
                        widgets::text(
                            ui,
                            Pos2::new(trect.left(), trect.top() + 22.0),
                            &account.subtitle,
                            12.0,
                            theme::text_faint(),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            // 只有当前账户能退出登录（其他账户先切过去）。
                            if account.active
                                && account.logged_in
                                && kit::button(ui, "LogOutTitle", false)
                            {
                                logout_open = true;
                            }
                            // 未登录账户：行内删除入口（确认后删注册表条目与该账户数据目录）。
                            if account.can_remove && kit::small_button(ui, "Delete", false) {
                                delete_target = Some(account.id.clone());
                            }
                        });
                    });
                });
                if !account.active && row.clicked() {
                    switch_to = Some(account.id.clone());
                }
            });
            ui.add_space(8.0);
        }
        ui.add_space(16.0);
        let (add_rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::hover());
        if kit::action_button_at(ui, add_rect, "add_account", "AddAccount", false) {
            // 跳到登录页：App 负责切换顶层视图，返回时恢复当前账户的会话
            open_login = true;
        }
        section_sep(ui);

        // ── 后台运行 ──
        kit::section_header(ui, "own.common.background_2");
        ui.add_space(8.0);
        paragraph(
            ui,
            "own.common.messages_and_notifications_keep_working_while_the_window_is_mini",
            12.0,
            theme::text_faint(),
        );
        ui.add_space(20.0);
        if kit::switch_card(
            ui,
            "own.common.use_efficiency_mode_while_running_in_background",
            "own.settings-account.sends_the_app_to_low_power_scheduling_10_seconds_after_minimizin",
            &mut settings.net_extra.background_efficiency,
            Vec2::new(44.0, 24.0),
        ) {
            changed = true;
        }
        section_sep(ui);

        // ── 更新 ──
        kit::section_header(ui, "VersionAndUpdates");
        ui.add_space(20.0);
        card_frame_pad(ui, false, 0, |ui| {
            if kit::switch_row(
                ui,
                "own.common.update_prompt",
                None,
                &mut settings.advanced.update_prompt,
            ) {
                changed = true;
            }
            kit::divider(ui);
            if kit::switch_row(
                ui,
                "own.common.auto_check_for_updates",
                None,
                &mut settings.advanced.update_check,
            ) {
                changed = true;
            }
            kit::divider(ui);
            if update_channel_row(ui, &mut settings.advanced.update_rc) {
                changed = true;
            }
        });
        ui.add_space(12.0);
        if kit::small_button_enabled(ui, "CheckForUpdates", false, !update_checking) {
            commands.push(kit::SettingsCommand::CheckForUpdates);
        }
        section_sep(ui);

        // ── 关于 ──
        kit::section_header(ui, "own.settings-account.about");
        ui.add_space(20.0);
        card_frame_pad(ui, false, 0, version_row);
        ui.add_space(20.0);
        card_frame_pad(ui, false, 0, |ui| {
            kv_line(
                ui,
                "own.common.data_center",
                if settings.advanced.test_dc {
                    "own.common.test_dc"
                } else {
                    "own.common.main_dc"
                },
            );
            kit::divider(ui);
            if settings.net_extra.custom_api {
                kv_line(ui, "API ID", &settings.advanced.api_id);
                kit::divider(ui);
                let hash = &settings.advanced.api_hash;
                let masked = if hash.chars().count() > 8 {
                    format!("{}…", hash.chars().take(8).collect::<String>())
                } else {
                    hash.clone()
                };
                kv_line(ui, "API Hash", &masked);
            } else {
                kv_line(
                    ui,
                    "own.common.api_credentials",
                    "own.common.built_in_default",
                );
            }
        });
    });

    if logout_open {
        let modal = kit::modal_dialog(
            ui.ctx(),
            "advanced_logout_confirm",
            "LogOutTitle",
            448.0,
            |ui| {
                paragraph(
                    ui,
                    "own.settings-account.logging_out_ends_the_local_session_for_this_account_and_you_ll_n",
                    13.0,
                    theme::text_muted(),
                );
            },
            Some(|ui: &mut Ui| -> kit::ModalChoice {
                if kit::button(ui, "LogOutTitle", true) {
                    kit::ModalChoice::Primary
                } else if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                    kit::ModalChoice::Close
                } else {
                    kit::ModalChoice::None
                }
            }),
        );
        if modal.primary {
            commands.push(kit::SettingsCommand::LogOut);
            note = Some(crate::i18n::tr_owned("own.legacy.signing_out"));
            logout_open = false;
        } else if modal.closed {
            logout_open = false;
        }
    }
    ui.data_mut(|data| data.insert_temp(logout_id, logout_open));

    if let Some(id) = delete_target.take() {
        let modal = kit::modal_dialog(
            ui.ctx(),
            "advanced_delete_account_confirm",
            "own.settings-account.delete_account",
            448.0,
            |ui| {
                paragraph(
                    ui,
                    "own.settings-account.removes_this_account_s_sign_in_data_and_cached_files_from_this_d",
                    13.0,
                    theme::text_muted(),
                );
            },
            Some(|ui: &mut Ui| -> kit::ModalChoice {
                if kit::button(ui, "Delete", true) {
                    kit::ModalChoice::Primary
                } else if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                    kit::ModalChoice::Close
                } else {
                    kit::ModalChoice::None
                }
            }),
        );
        if modal.primary {
            out.delete_local_account = Some(id);
        } else if !modal.closed {
            // 还没确认 / 关闭：目标写回 ctx，下一帧继续弹。
            delete_target = Some(id);
        }
    }
    ui.data_mut(move |data| data.insert_temp(delete_confirm_id, delete_target));

    out.changed = changed;
    out.note = note;
    out.open_login = open_login;
    out.switch_account = switch_to;
    out.commands = commands;
    out
}

/// 只读键值行。
fn kv_line(ui: &mut Ui, label: &str, value: &str) {
    // 右侧值是裸 layout_no_wrap 绘制，不会自动 tr_owned（AGENTS §5.1）。
    let value = crate::i18n::tr_owned(value);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(rect.left() + 16.0, rect.center().y - 8.0),
        label,
        14.0,
        theme::text_muted(),
    );
    let g = ui.painter().layout_no_wrap(
        value.to_owned(),
        FontId::monospace(13.5),
        theme::text_primary(),
    );
    ui.painter().galley(
        Pos2::new(
            rect.right() - 16.0 - g.size().x,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::text_primary(),
    );
}
