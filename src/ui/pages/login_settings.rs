//! 登录设置弹窗（语言 / API / 代理；桌面另有数据目录）。
//!
//! 面板固定在窗口右上：x = 窗口宽 - 16 - 416，y = 标题栏高(32) + 8，
//! 宽 416、最大高 480、圆角 16、卡片底 + 1px 描边 + 阴影。

use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::auth::AuthAction;
use crate::settings::{LangPackInfo, Settings};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::{settings_kit as kit, widgets};

#[derive(Default)]
pub struct LoginSettings {
    pub open: bool,
    pub tab: usize,
    pub test_dc: bool,
    pub custom_api: bool,
    pub api_id: String,
    pub api_hash: String,
    /// 0 跟随系统 / 1 始终系统 / 2 禁用 / 3 手动
    pub proxy_mode: usize,
    pub proxy_kind: usize,
    pub proxy_host: String,
    pub proxy_port: String,
    pub proxy_path: String,
    pub proxy_secret: String,
    pub system_proxy: Option<String>,
    pub proxy_error: Option<String>,
    /// 当前/自定义数据目录
    pub data_path: String,
    pub data_current: String,
    pub data_error: Option<String>,
}

impl LoginSettings {
    /// 开关弹窗；打开时从设置同步一次表单。
    pub fn toggle(&mut self, settings: &Settings) {
        self.open = !self.open;
        if self.open {
            self.sync(settings);
        }
    }

    /// 把持久化设置同步到表单（每次打开时重新同步，避免残留旧值）。
    pub fn sync(&mut self, settings: &Settings) {
        self.test_dc = settings.advanced.test_dc;
        self.api_id = settings.advanced.api_id.clone();
        self.api_hash = settings.advanced.api_hash.clone();
        self.custom_api = self
            .api_id
            .trim()
            .parse::<i64>()
            .map(|v| v > 0 && v != 20_012_972)
            .unwrap_or(false)
            && self.api_hash.trim().len() == 32;
        self.proxy_mode = settings.proxy.effective_mode();
        self.proxy_kind = settings.proxy.kind_index.min(2);
        self.proxy_host = settings.proxy.host.clone();
        self.proxy_port = settings.proxy.port.clone();
        self.proxy_path = settings.proxy.path.clone();
        self.proxy_secret = settings.proxy.secret.clone();
        self.system_proxy = crate::system_proxy::current().map(|p| p.label());
        self.proxy_error = None;
        self.data_current = crate::tdlib::default_data_dir().display().to_string();
        self.data_path = self.data_current.clone();
        self.data_error = None;
    }
}

/// 面板宽度 w-[26rem] = 416pt。
const PANEL_W: f32 = 416.0;
/// 面板最大高度 max-h-[30rem] = 480pt。
const PANEL_H: f32 = 480.0;
/// 顶栏高度：pt-2(8) + 32pt 选项卡 + 底部 1px 分隔线。
const HEADER_H: f32 = 41.0;
/// 标题栏高度（App 的顶栏），面板从它下方 8pt 开始。
const TITLE_BAR_H: f32 = 32.0;
/// 可见 tab 数量：Android 不能自定义数据目录，不显示数据 tab。
#[cfg(target_os = "android")]
const VISIBLE_TABS: usize = 3;
#[cfg(not(target_os = "android"))]
const VISIBLE_TABS: usize = 4;

fn api_error_id() -> egui::Id {
    egui::Id::unique("login_settings_api_error")
}

fn open_flag_id() -> egui::Id {
    egui::Id::unique("login_settings_open")
}

pub fn ui(
    state: &mut LoginSettings,
    ctx: &egui::Context,
    settings: &mut Settings,
    lang_packs: &[LangPackInfo],
) -> Vec<AuthAction> {
    let mut actions: Vec<AuthAction> = Vec::new();
    if !state.open {
        return actions;
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        ctx.data_mut(|d| d.insert_temp(open_flag_id(), false));
        actions.push(AuthAction::ToggleLoginSettings);
        return actions;
    }
    // 登录页右上角按钮靠这个临时标记画选中态（页面拿不到 LoginSettings 本体）。
    ctx.data_mut(|d| d.insert_temp(open_flag_id(), true));
    // 平台隐藏数据 tab 后，旧的 tab 状态（例如调试直达 data）不能留下空白面板。
    if state.tab >= VISIBLE_TABS {
        state.tab = 0;
    }

    let screen = ctx.content_rect();
    let panel_w = PANEL_W.min((screen.width() - 24.0).max(260.0));
    let pos = Pos2::new(
        (screen.right() - 16.0 - panel_w).max(8.0),
        TITLE_BAR_H + 8.0,
    );

    let mut close = false;
    let response = egui::Area::new(egui::Id::unique("login_settings_panel"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            ui.set_width(panel_w);
            ui.set_max_height(PANEL_H);
            egui::Frame::new()
                .fill(theme::card_bg())
                .stroke(Stroke::new(1.0, theme::divider()))
                .corner_radius(16)
                .shadow(theme::glass_shadow())
                .inner_margin(egui::Margin::same(0))
                .show(ui, |ui| {
                    ui.set_width(panel_w);
                    if header(ui, state) {
                        close = true;
                    }
                    let scroll_salt = ("login_settings_scroll", state.tab);
                    crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
                    crate::ui::components::touch_scroll::vertical(scroll_salt)
                        .max_height(PANEL_H - HEADER_H)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            egui::Frame::new()
                                .inner_margin(egui::Margin::same(16))
                                .show(ui, |ui| match state.tab {
                                    0 => language_tab(ui, settings, lang_packs, &mut actions),
                                    1 => api_tab(ui, state, &mut actions),
                                    2 => proxy_tab(ui, state, settings, &mut actions),
                                    #[cfg(not(target_os = "android"))]
                                    _ => data_tab(ui, state, &mut actions),
                                    #[cfg(target_os = "android")]
                                    _ => {}
                                });
                        });
                });
        });
    let panel_rect = response.response.rect;

    // 点击面板外关闭。用「按下」判断：打开面板的那次点击发生在松手帧，
    // 不会在弹出当帧把自己立刻关掉。
    if !close && ctx.input(|i| i.pointer.any_pressed()) {
        if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
            if !panel_rect.contains(pos) {
                close = true;
            }
        }
    }

    // 应用参数 / 应用代理后 App 会关闭面板，同步一下登录页按钮的选中态。
    let applied = actions
        .iter()
        .any(|a| matches!(a, AuthAction::ApplyApi { .. }));
    if close {
        actions.push(AuthAction::ToggleLoginSettings);
    }
    if close || applied {
        ctx.data_mut(|d| d.insert_temp(open_flag_id(), false));
    }
    actions
}

// ── 顶栏：可见 tab + 关闭 ───────────────────────────────────

fn header(ui: &mut Ui, state: &mut LoginSettings) -> bool {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, HEADER_H), Sense::hover());
    // 底部 1px 分隔线
    ui.painter().line_segment(
        [
            Pos2::new(rect.left(), rect.bottom() - 0.5),
            Pos2::new(rect.right(), rect.bottom() - 0.5),
        ],
        Stroke::new(1.0, theme::divider()),
    );

    let labels = vec![
        crate::i18n::tr("Language", "Language"),
        "API".to_owned(),
        crate::i18n::tr("ProxySettings", "ProxySettings"),
    ];
    #[cfg(not(target_os = "android"))]
    let labels = labels
        .into_iter()
        .chain([crate::i18n::tr("DataSettings", "WalletSigningData")])
        .collect::<Vec<_>>();
    let mut x = rect.left() + 8.0;
    for (i, label) in labels.iter().enumerate() {
        let on = state.tab == i;
        let color = if on {
            theme::brand()
        } else {
            theme::text_muted()
        };
        let g = ui
            .painter()
            .layout_no_wrap((*label).to_owned(), FontId::proportional(12.0), color);
        let tab_w = g.size().x + 24.0;
        let tab = Rect::from_min_size(
            Pos2::new(x, rect.top() + 4.0),
            Vec2::new(tab_w, HEADER_H - 8.0),
        );
        let resp = ui.interact(
            tab,
            ui.scope_id().with(("login_settings_tab", i)),
            Sense::click(),
        );
        if !on && resp.hovered() {
            ui.painter().rect_filled(tab, 6.0, theme::list_hover());
        }
        ui.painter().galley(
            Pos2::new(
                tab.center().x - g.size().x * 0.5,
                tab.center().y - g.size().y * 0.5,
            ),
            g,
            color,
        );
        if on {
            // 选中：底部 2px 品牌下划线
            let underline = Rect::from_min_max(
                Pos2::new(tab.left() + 4.0, rect.bottom() - 3.0),
                Pos2::new(tab.right() - 4.0, rect.bottom() - 1.0),
            );
            ui.painter().rect_filled(underline, 1.0, theme::brand());
        }
        if resp.clicked() {
            state.tab = i;
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        x += tab_w;
    }

    // 右上角 X
    let close_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 6.0 - 14.0, rect.center().y),
        Vec2::splat(28.0),
    );
    let close_resp = ui.interact(
        close_rect,
        ui.scope_id().with("login_settings_close"),
        Sense::click(),
    );
    if close_resp.hovered() {
        ui.painter()
            .circle_filled(close_rect.center(), 14.0, theme::list_hover());
    }
    icons::paint(
        ui,
        Icon::Close,
        Rect::from_center_size(close_rect.center(), Vec2::splat(16.0)),
        theme::text_muted(),
    );
    let clicked = close_resp.clicked();
    close_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    clicked
}

// ── 语言 ───────────────────────────────────────────────────

fn language_tab(
    ui: &mut Ui,
    settings: &mut Settings,
    lang_packs: &[LangPackInfo],
    actions: &mut Vec<AuthAction>,
) {
    let current = settings.language.effective_pack_id();
    let mut seen = std::collections::HashSet::new();
    for pack in lang_packs {
        let selected = current == pack.id;
        // 语言名用 native_name，不参与 UI 翻译（否则「简体中文」会被翻成 English）。
        let label = pack.display_name();
        if !seen.insert(label.to_owned()) {
            continue;
        }
        // 未缓存的包也能点：App 会先回退英文，再从 TDLib 下载并缓存。
        if language_row(ui, label, selected, pack.is_installed).clicked() {
            actions.push(AuthAction::ApplyLanguage {
                pack_id: pack.id.clone(),
                native_name: label.to_owned(),
            });
        }
    }

    ui.add_space(10.0);
    if lang_packs.is_empty() {
        note(ui, "正在获取语言包列表…", 11.0, theme::text_faint());
        return;
    }
    note(
        ui,
        "own.settings-account.switches_immediately_after_selection_uncached_language_packs_are",
        11.0,
        theme::text_faint(),
    );
}

/// 登录设置里的语言行：选中底色 + 勾选；未缓存弱化显示。
fn language_row(ui: &mut Ui, label: &str, selected: bool, installed: bool) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 8.0, theme::brand_softer());
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::list_hover());
    }
    let color = if selected {
        theme::brand()
    } else if installed {
        theme::text_primary()
    } else {
        theme::text_faint()
    };
    // 语言名是 native_name，不能被 tr_owned 再翻译一次。
    let g = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(14.0), color);
    ui.painter().galley(
        Pos2::new(rect.left() + 12.0, rect.center().y - g.size().y * 0.5),
        g,
        color,
    );
    if selected {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                Pos2::new(rect.right() - 12.0 - 7.0, rect.center().y),
                Vec2::splat(14.0),
            ),
            theme::brand(),
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ── API ────────────────────────────────────────────────────

fn api_tab(ui: &mut Ui, state: &mut LoginSettings, actions: &mut Vec<AuthAction>) {
    note(
        ui,
        "own.common.changes_take_effect_after_rebuilding_the_tdlib_client_you_may_ne",
        12.0,
        theme::text_faint(),
    );
    ui.add_space(12.0);
    info_bar(
        ui,
        "own.common.these_settings_only_affect_the_new_account_being_signed_in_exist",
    );
    ui.add_space(12.0);

    kit::switch_card(
        ui,
        "own.common.use_test_data_center",
        "own.common.connect_to_telegram_test_servers",
        &mut state.test_dc,
        Vec2::new(38.0, 22.0),
    );
    if kit::switch_card(
        ui,
        "own.common.custom_api_id_hash",
        "own.settings-account.connect_to_telegram_with_custom_api_credentials",
        &mut state.custom_api,
        Vec2::new(38.0, 22.0),
    ) {
        // 刚打开自定义凭据时，把已保存的值留在输入框里即可，无需清空
    }

    if state.custom_api {
        ui.add_space(8.0);
        field_label(ui, "API ID");
        input_field(ui, "12345", &mut state.api_id);
        ui.add_space(8.0);
        field_label(ui, "API Hash");
        input_field(
            ui,
            "own.common.32_character_hex_string",
            &mut state.api_hash,
        );
    }

    ui.add_space(8.0);
    let error: Option<String> = ui.ctx().data(|d| d.get_temp(api_error_id()));
    if let Some(error) = error.filter(|e| !e.is_empty()) {
        // 校验文案以中文原文入表，绘制时统一翻译（note 走自绘，不会自动 tr_owned）。
        note(ui, &crate::i18n::tr_owned(&error), 12.0, theme::error());
        ui.add_space(4.0);
    }

    let clicked = ui
        .with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            kit::button(ui, "own.common.apply_and_restart", true)
        })
        .inner;
    if clicked {
        let mut invalid: Option<String> = None;
        if state.custom_api {
            let id = state.api_id.trim();
            if !id.parse::<i64>().map(|v| v > 0).unwrap_or(false) {
                invalid = Some(crate::i18n::tr_owned(
                    "own.legacy.api_id_must_be_a_positive_integer",
                ));
            } else {
                let hash = state.api_hash.trim();
                if hash.len() != 32 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
                    invalid = Some(crate::i18n::tr_owned(
                        "own.legacy.api_hash_must_be_a_32_character_hexadecimal_string",
                    ));
                }
            }
        }
        if let Some(message) = invalid {
            ui.ctx()
                .data_mut(|d| d.insert_temp(api_error_id(), message));
        } else {
            ui.ctx()
                .data_mut(|d| d.insert_temp(api_error_id(), String::new()));
            actions.push(AuthAction::ApplyApi {
                test_dc: state.test_dc,
                api_id: if state.custom_api {
                    state.api_id.trim().to_owned()
                } else {
                    String::new()
                },
                api_hash: if state.custom_api {
                    state.api_hash.trim().to_owned()
                } else {
                    String::new()
                },
            });
        }
    }
}

// ── 代理 ───────────────────────────────────────────────────

fn proxy_tab(
    ui: &mut Ui,
    state: &mut LoginSettings,
    _settings: &mut Settings,
    actions: &mut Vec<AuthAction>,
) {
    let system_text = state
        .system_proxy
        .clone()
        .map(|p| {
            crate::i18n::tr_owned("own.settings-account.current_system_proxy").replacen("{}", &p, 1)
        })
        .unwrap_or_else(|| crate::i18n::tr_owned("own.legacy.no_system_proxy_detected"));

    proxy_mode_row(
        ui,
        state,
        0,
        "own.settings-account.follow_system_proxy",
        "own.common.use_system_proxy_when_enabled_direct_when_disabled",
    );
    proxy_mode_row(
        ui,
        state,
        1,
        &crate::i18n::tr("UseSystemProxySettings", "UseSystemProxySettings"),
        &system_text,
    );
    proxy_mode_row(
        ui,
        state,
        2,
        &crate::i18n::tr("DisableProxy", "DisableProxy"),
        "own.settings-account.connect_to_telegram_directly_without_a_proxy",
    );
    proxy_mode_row(
        ui,
        state,
        3,
        "own.common.custom_proxies",
        "own.settings-account.manually_enter_a_socks5_http_web_proxy",
    );

    if state.proxy_mode == 3 {
        ui.add_space(10.0);
        note(ui, "own.common.type", 12.0, theme::text_muted());
        ui.add_space(6.0);
        kit::segment_compact(
            ui,
            "login_proxy_kind",
            &["SOCKS5", "HTTP", "Web"],
            &mut state.proxy_kind,
        );
        ui.add_space(10.0);

        field_label(
            ui,
            if state.proxy_kind == 2 {
                "own.settings-account.domain"
            } else {
                "UseProxyAddress"
            },
        );
        input_field(ui, "127.0.0.1", &mut state.proxy_host);
        ui.add_space(8.0);
        field_label(ui, "UseProxyPort");
        input_field(ui, "443", &mut state.proxy_port);

        if state.proxy_kind == 2 {
            ui.add_space(8.0);
            field_label(ui, "own.settings-account.path_optional");
            input_field(ui, "/", &mut state.proxy_path);
            ui.add_space(8.0);
            field_label(ui, "own.settings-account.secret_optional");
            input_field(
                ui,
                "own.settings-account.proxy_secret",
                &mut state.proxy_secret,
            );
            note(
                ui,
                "own.settings-account.dlib_proxytypeweb_domain_port_443_the_path_and_secret_are_provid",
                11.0,
                theme::text_faint(),
            );
        }
        ui.add_space(8.0);
    }

    if let Some(error) = state.proxy_error.clone().filter(|e| !e.is_empty()) {
        note(ui, &error, 12.0, theme::error());
        ui.add_space(4.0);
    }

    let clicked = ui
        .with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            kit::button(ui, "ApplyTheme", true)
        })
        .inner;
    if clicked {
        let mode = state.proxy_mode.min(3);
        let kind = state.proxy_kind.min(2);
        let host = state.proxy_host.trim().to_owned();
        let mut invalid: Option<String> = None;
        let mut port = 0_u16;
        if mode == 3 {
            if host.is_empty() {
                invalid = Some(crate::i18n::tr_owned("own.legacy.enter_the_proxy_host"));
            } else if kind == 2 {
                // proxyTypeWeb 固定 443。
                port = 443;
            } else {
                match state.proxy_port.trim().parse::<u16>() {
                    Ok(p) if p > 0 => port = p,
                    _ => {
                        invalid = Some(crate::i18n::tr_owned(
                            "own.legacy.port_must_be_a_number_between_1_and_65535",
                        ))
                    }
                }
            }
        }
        if let Some(message) = invalid {
            state.proxy_error = Some(message);
        } else {
            state.proxy_error = None;
            actions.push(AuthAction::ApplyProxy {
                mode,
                kind,
                host,
                port,
                path: state.proxy_path.trim().to_owned(),
                secret: state.proxy_secret.trim().to_owned(),
            });
        }
    }
}

/// 登录设置代理模式单选项（跟随系统 / 系统 / 禁用 / 自定义）。
fn proxy_mode_row(ui: &mut Ui, state: &mut LoginSettings, mode: usize, title: &str, desc: &str) {
    let selected = state.proxy_mode == mode;
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 8.0, theme::brand_softer());
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::list_hover());
    }
    let color = if selected {
        theme::brand()
    } else {
        theme::text_primary()
    };
    widgets::text(
        ui,
        Pos2::new(rect.left() + 12.0, rect.top() + 7.0),
        title,
        13.5,
        color,
    );
    let desc = crate::i18n::tr_owned(desc);
    let desc_color = if selected {
        theme::brand()
    } else {
        theme::text_faint()
    };
    let g = ui.painter().layout(
        desc,
        FontId::proportional(11.0),
        desc_color,
        (rect.width() - 52.0).max(80.0),
    );
    ui.painter().galley(
        Pos2::new(rect.left() + 12.0, rect.top() + 27.0),
        g,
        desc_color,
    );
    let center = Pos2::new(rect.right() - 18.0, rect.center().y);
    ui.painter().circle_stroke(
        center,
        8.0,
        Stroke::new(
            2.0,
            if selected {
                theme::brand()
            } else {
                theme::divider()
            },
        ),
    );
    if selected {
        ui.painter().circle_filled(center, 4.0, theme::brand());
    }
    if resp.clicked() {
        state.proxy_mode = mode;
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
}

// ── 数据目录 ───────────────────────────────────────────────

#[cfg(not(target_os = "android"))]
fn data_tab(ui: &mut Ui, state: &mut LoginSettings, actions: &mut Vec<AuthAction>) {
    note(
        ui,
        &crate::i18n::tr_owned("own.settings-misc.current_data_folder").replacen(
            "{}",
            &state.data_current,
            1,
        ),
        12.0,
        theme::text_muted(),
    );
    ui.add_space(6.0);
    let (release_dir, dev_dir) = crate::paths::portable_dir_names();
    note(
        ui,
        &crate::i18n::tr_owned(
            "own.settings-account.default_portable_directory_same_level_as_the_exe_dev_builds_use",
        )
        .replacen(
            "{}",
            &crate::paths::portable_data_dir().display().to_string(),
            1,
        )
        .replacen("{}", release_dir, 1)
        .replacen("{}", dev_dir, 1),
        11.0,
        theme::text_faint(),
    );
    note(
        ui,
        &crate::i18n::tr_owned(
            "own.settings-misc.system_fallback_folder_used_automatically_when_the_exe_folder_is",
        )
        .replacen(
            "{}",
            &crate::paths::system_data_dir().display().to_string(),
            1,
        ),
        11.0,
        theme::text_faint(),
    );
    ui.add_space(12.0);

    field_label(ui, "own.settings-account.custom_data_directory");
    input_field(ui, "D:\\tdeeeg-data", &mut state.data_path);
    ui.add_space(8.0);
    if kit::small_button(ui, "own.settings-account.choose_folder", false) {
        if let Some(dir) =
            crate::filedlg::FileDialog::new(crate::filedlg::PickPurpose::PickDataFolder)
                .set_directory(&state.data_current)
                .pick_folder()
        {
            state.data_path = dir.display().to_string();
            state.data_error = None;
        }
    }
    ui.add_space(8.0);

    if let Some(error) = state.data_error.clone().filter(|e| !e.is_empty()) {
        note(ui, &error, 12.0, theme::error());
        ui.add_space(4.0);
    }

    note(
        ui,
        "own.settings-account.takes_effect_after_restarting_the_app_existing_data_isn_t_migrat",
        11.0,
        theme::text_faint(),
    );
    ui.add_space(10.0);

    let reset = ui
        .with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let apply = kit::button(ui, "ApplyTheme", true);
            let reset = kit::small_button(ui, "Reset", false);
            (apply, reset)
        })
        .inner;
    if reset.1 {
        actions.push(AuthAction::SetDataLocation { path: None });
    }
    if reset.0 {
        let path = state.data_path.trim().to_owned();
        if path.is_empty() {
            state.data_error = Some(crate::i18n::tr_owned(
                "own.legacy.enter_a_data_directory_or_tap_restore_default",
            ));
        } else if !std::path::Path::new(&path).is_absolute() {
            state.data_error = Some(crate::i18n::tr_owned(
                "own.legacy.the_data_directory_must_be_an_absolute_path",
            ));
        } else {
            state.data_error = None;
            actions.push(AuthAction::SetDataLocation { path: Some(path) });
        }
    }
}

// ── 小工具 ─────────────────────────────────────────────────

/// 可换行说明文字，返回占用高度。
fn note(ui: &mut Ui, text: &str, size: f32, color: Color32) -> f32 {
    let text = crate::i18n::tr_owned(text);
    let width = ui.available_width();
    let galley = ui
        .painter()
        .layout(text, FontId::proportional(size), color, width);
    let height = galley.size().y;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
    height
}

/// 品牌浅底的说明条（Icon::Info + 12pt 品牌色）。
fn info_bar(ui: &mut Ui, text: &str) {
    let text = crate::i18n::tr_owned(text);
    let width = ui.available_width();
    let galley = ui.painter().layout(
        text,
        FontId::proportional(12.0),
        theme::brand(),
        (width - 42.0).max(80.0),
    );
    let height = galley.size().y + 20.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    ui.painter().rect_filled(rect, 8.0, theme::brand_softer());
    icons::paint(
        ui,
        Icon::Info,
        Rect::from_min_size(
            Pos2::new(rect.left() + 10.0, rect.top() + 10.0),
            Vec2::splat(14.0),
        ),
        theme::brand(),
    );
    ui.painter().galley(
        Pos2::new(rect.left() + 32.0, rect.top() + 10.0),
        galley,
        theme::brand(),
    );
}

/// 输入框上方的小标签（text-xs text-gray-500）。
fn field_label(ui: &mut Ui, label: &str) {
    note(ui, label, 12.0, theme::text_muted());
    ui.add_space(6.0);
}

/// 40pt 高的单行输入框（segmented_track 底 + 1px 描边 + 圆角 8）。
fn input_field(ui: &mut Ui, hint: &str, value: &mut String) {
    // 占位提示是自绘 hint_text，不会自动 tr_owned（AGENTS §7.1）。
    let hint = crate::i18n::tr_owned(hint);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 40.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 8.0, theme::segmented_track());
    let inner = rect.shrink2(Vec2::new(9.0, 0.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 0.0;
    let resp = child.add(
        egui::TextEdit::singleline(value)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::same(0))
            .text_color(theme::text_primary())
            .hint_text(egui::RichText::new(hint).color(theme::text_faint()))
            .font(FontId::proportional(14.0))
            .desired_width(inner.width()),
    );
    let stroke = if resp.has_focus() {
        theme::brand()
    } else {
        theme::divider()
    };
    ui.painter()
        .rect_stroke(rect, 8.0, Stroke::new(1.0, stroke), StrokeKind::Inside);
}
