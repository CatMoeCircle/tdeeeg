//! Authorization state routing and login actions.

use super::*;

use crate::accounts::PendingReuse;
use crate::tdlib::api::td_api as td;

/// 是否启用扫码登录。Android 没有二维码登录入口：不请求二维码、不进入
/// WaitOtherDeviceConfirmation，直接手机号登录；桌面保持二维码 + 手机号双栏。
pub(super) fn qr_login_supported(on_android: bool) -> bool {
    !on_android
}

impl App {
    /// 登录页（手机号 / 二维码等待确认）需要国家区号；只请求一次。
    pub(super) fn ensure_login_countries(&mut self) {
        if !self.auth.countries_requested {
            self.auth.countries_requested = true;
            self.dispatch_auth_actions(vec![AuthAction::GetCountries]);
        }
    }

    pub(super) fn apply_auth_state(&mut self) {
        let state = self.auth.state.clone();
        match state {
            AuthState::WaitTdlibParameters => {
                self.view = AuthView::Splash;
                if !self.params_sent {
                    self.params_sent = true;
                    let config = self.tdlib_config();
                    match tdlib::set_tdlib_parameters(&self.accounts.active_dir(), &config) {
                        Ok(request) => {
                            eprintln!("[tdlib] 发送 setTdlibParameters");
                            // 发送失败（客户端已不在等）不能只打一行日志：否则授权态
                            // 停在 WaitTdlibParameters，开屏会一直转圈。
                            match self.send_result(request) {
                                Ok(()) => {
                                    // 代理在参数提交后立刻应用一次，保证自动登录/新账户
                                    // 都走设置里的代理（TDLib 不持久化代理）。
                                    self.apply_saved_proxy();
                                }
                                Err(error) => {
                                    eprintln!("[tdlib] 发送 setTdlibParameters 失败: {error}");
                                    self.boot_error = Some(error);
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("[tdlib] 构造 setTdlibParameters 失败: {e}");
                            self.boot_error = Some(e);
                        }
                    }
                }
            }
            AuthState::WaitEncryptionKey => {
                // 参数里 database_encryption_key 为空时 TDLib 会自动推进；保持开屏即可
                self.view = AuthView::Splash;
            }
            AuthState::WaitPhoneNumber => {
                self.view = AuthView::Login;
                self.boot_error = None;
                #[cfg(target_os = "android")]
                {
                    // 回到干净手机号页：旧二维码授权态已清理成功，重置恢复次数。
                    self.android_qr_recovery_attempts = 0;
                }
                self.apply_saved_proxy();
                self.ensure_login_countries();
                if let Some(phone) = self.queued_phone.take() {
                    // 从二维码切回手机号时这里补发号码，同样要先过重复登录预检。
                    if let Some(duplicate) = self.duplicate_login_for(&phone) {
                        self.auth.duplicate_login = Some(duplicate);
                        self.auth.set_phone_input(&phone);
                    } else {
                        self.push_phone_login(&phone);
                    }
                }

                // 桌面：手机号页自动拉起二维码；有排队请求（点过下一步）时不抢流程。
                // 链接 5s 没到会由 tick_login_qr 继续重试（代理/网络不通时 TDLib 不回链接）。
                // Android：没有二维码入口，不请求，直接手机号登录。
                if qr_login_supported(cfg!(target_os = "android")) {
                    self.ensure_qr_request();
                }
            }
            AuthState::WaitOtherDeviceConfirmation { .. } => {
                self.view = AuthView::Login;
                self.boot_error = None;
                self.ensure_login_countries();
                #[cfg(target_os = "android")]
                {
                    // 安卓没有扫码登录，不能停在这个状态：清掉旧版留下的二维码授权态并重建，
                    // 直接回 WaitPhoneNumber 手机号登录（期间停在开屏，不在手机号页假装能输）。
                    self.recover_android_qr_state();
                }
            }
            AuthState::WaitCode(_) => {
                self.view = AuthView::Code;
                self.boot_error = None;
            }
            AuthState::WaitPassword(_) => {
                self.view = AuthView::Password;
            }
            AuthState::WaitRegistration => {
                self.view = AuthView::Register;
                self.boot_error = None;
            }
            AuthState::WaitEmailAddress => {
                self.view = AuthView::EmailAddress;
                self.boot_error = None;
            }
            AuthState::WaitEmailCode(_) => {
                self.view = AuthView::EmailCode;
                self.boot_error = None;
            }
            AuthState::WaitPremiumPurchase => {
                self.view = AuthView::Login;
            }
            AuthState::Ready => {
                let account_id = self.accounts.active_id().to_owned();
                let phone = self.auth.phone_e164().unwrap_or_default();
                if let Err(error) = self.accounts.mark_ready(&account_id, &phone) {
                    eprintln!("[accounts] 保存登录状态失败: {error}");
                }
                if self.add_account {
                    self.add_account = false;
                    self.add_account_prev_id = None;
                    crate::ui::components::toast::success("own.appdata.signed_in_successfully");
                }
                // 「添加账户」打开的登录页不抢回主界面：返回按钮会还原进入前的会话
                if !self.add_account {
                    self.view = AuthView::Main;
                }
                self.boot_error = None;
                if !self.main_loaded {
                    self.main_loaded = true;
                    // 首屏真实数据
                    // 1) 会话列表（主 + 归档）先发 → TDLib 用 updateNewChat 推完整 chat；
                    // 2) 自己的资料（getMe）与通讯录（getContacts）紧随其后并发发；
                    // 3) 都不 await，谁的回复先到就先渲染谁（界面按数据到达逐块填充）。
                    self.request_chat_list(false);
                    self.request_chat_list(true);
                    // accounts.json 已有 tg id / 名称时不再 getMe：启动直接用缓存，
                    // 后续资料变化由 updateUser 回写注册表。
                    let cached = self
                        .accounts
                        .record(&account_id)
                        .map(|account| account.tg_id.is_some())
                        .unwrap_or(false);
                    if cached {
                        self.profile_synced = true;
                        self.apply_cached_account_identity(&account_id);
                    } else {
                        self.queue.push(
                            "get_me".to_owned(),
                            crate::tdlib::queue::Priority::High,
                            td::get_me(),
                        );
                    }
                    self.queue.push(
                        "get_contacts".to_owned(),
                        crate::tdlib::queue::Priority::Normal,
                        td::get_contacts(),
                    );
                    // 会话页头副标题需要官方服务通知 / Replies / Verification bot 的 chat id：
                    // 复用 server.options 的 updateOption + optionValueInteger 通路
                    // （与 Unigram OptionsService 同源，避免硬编码非 777000 的特殊 bot id）。
                    for option in [
                        "replies_bot_chat_id",
                        "verification_codes_bot_chat_id",
                        "telegram_service_notifications_chat_id",
                    ] {
                        self.queue.push(
                            format!("settings:option:{option}"),
                            crate::tdlib::queue::Priority::Low,
                            td::get_option(option.to_owned()),
                        );
                    }
                }
            }
            AuthState::Closing | AuthState::LoggingOut | AuthState::Closed => {
                self.view = AuthView::Splash;
                crate::ui::components::toast::info(self.auth.state.label().to_owned());
            }
            AuthState::Unknown => {
                self.view = AuthView::Splash;
            }
        }
        // TDLib 参数已提交且进入下一个授权态：这时才能查语言包列表 / 同步当前语言。
        if self.params_sent && !matches!(&self.auth.state, AuthState::WaitTdlibParameters) {
            self.ensure_language_packs();
        }
    }

    /// 拉取登录二维码。
    ///
    /// 只发 requestQrCodeAuthentication，不锁手机号表单
    /// 请求在飞时不发，避免抢走正在进行的手机号登录。
    pub(super) fn ensure_qr_request(&mut self) {
        if !qr_login_supported(cfg!(target_os = "android")) {
            return;
        }
        if self.mock || !self.auth.qr_link.is_empty() || self.auth.is_pending() {
            return;
        }
        if !matches!(self.auth.state, AuthState::WaitPhoneNumber) {
            return;
        }
        let now = std::time::Instant::now();
        if self.auth.qr_requested && !self.auth.qr_needs_retry(now) {
            return;
        }
        self.auth.note_qr_request();
        // 把本机其它已登录账户的 user id 一起带上：
        // Telegram 据此不再把扫码确认推给这些账号，避免扫出「同一账号再登一次」
        // 以及 AUTH_TOKEN_ALREADY_ACCEPTED。测试 DC 与当前槽位排除在外。
        self.send(
            td::request_qr_code_authentication(self.other_account_user_ids()).with_extra("auth_qr"),
        );
    }

    /// 每帧：登录页二维码链接迟迟不来时重试（无网络 / 代理不通会一直空着）。
    pub(super) fn tick_login_qr(&mut self) {
        if !qr_login_supported(cfg!(target_os = "android")) {
            return;
        }
        if self.view != AuthView::Login || self.mock {
            return;
        }
        if self.auth.qr_needs_retry(std::time::Instant::now()) {
            self.ensure_qr_request();
        }
    }

    /// 执行页面返回的登录动作。
    pub(super) fn dispatch_auth_actions(&mut self, actions: Vec<AuthAction>) {
        for action in actions {
            match action {
                AuthAction::SetPhone(phone) => {
                    // Android 没有二维码登录：若仍是旧版留下的 WaitOtherDeviceConfirmation，
                    // 不提示「切换为手机号登录」也不让用户看到重启流程，后台清库重建并在
                    // 新客户端到 WaitPhoneNumber 时自动补发这个号码。
                    #[cfg(target_os = "android")]
                    if matches!(
                        self.auth.state,
                        AuthState::WaitOtherDeviceConfirmation { .. }
                    ) {
                        self.queued_phone = Some(phone.clone());
                        self.recover_android_qr_state();
                        continue;
                    }
                    #[cfg(not(target_os = "android"))]
                    if matches!(
                        self.auth.state,
                        AuthState::WaitOtherDeviceConfirmation { .. }
                    ) {
                        // TDLib 在 WaitOtherDeviceConfirmation 下不接受 setAuthenticationPhoneNumber：
                        // 回到 WaitPhoneNumber 再补发号码。
                        // 二维码的 login_token 会写进本地数据库，只重建客户端会从库里恢复出
                        // **同一个** WaitOtherDeviceConfirmation（号码永远发不出去），所以这条
                        // 路径必须连本地数据库一起清掉（对照 force_reinit_active）。
                        self.queued_phone = Some(phone.clone());
                        self.restart_tdlib_clearing_local_data();
                        // AuthSession 已重建，把号码回填到输入框，免得用户以为白输了
                        self.auth.set_phone_input(&phone);
                        crate::ui::components::toast::info("已切换为手机号登录…");
                        continue;
                    }
                    // 发号码之前先做重复登录预检：本地已登录账户里已经用过这个号码时
                    // 不再发 setAuthenticationPhoneNumber，先让用户确认切换。
                    if let Some(duplicate) = self.duplicate_login_for(&phone) {
                        self.auth.duplicate_login = Some(duplicate);
                        self.auth.clear_pending();
                        continue;
                    }
                    self.push_phone_login(&phone);
                }
                AuthAction::CheckCode(code) => {
                    self.auth.set_pending(AuthPending::Code);
                    self.send(td::check_authentication_code(code).with_extra("auth_code"));
                }
                AuthAction::CheckPassword(password) => {
                    self.auth.set_pending(AuthPending::Password);
                    self.send(
                        td::check_authentication_password(password).with_extra("auth_password"),
                    );
                }
                AuthAction::RegisterUser {
                    first_name,
                    last_name,
                } => {
                    self.auth.set_pending(AuthPending::Register);
                    self.send(
                        td::register_user(first_name, last_name, false).with_extra("auth_register"),
                    );
                }
                AuthAction::SetEmail(address) => {
                    self.auth.set_pending(AuthPending::Email);
                    self.send(
                        td::set_authentication_email_address(address).with_extra("auth_email"),
                    );
                }
                AuthAction::CheckEmailCode(code) => {
                    self.auth.set_pending(AuthPending::EmailCode);
                    self.send(
                        td::check_authentication_email_code(
                            td::EmailAddressAuthentication::emailAddressAuthenticationCode { code },
                        )
                        .with_extra("auth_email_code"),
                    );
                }
                AuthAction::RequestPasswordRecovery => {
                    self.auth.set_pending(AuthPending::PasswordRecovery);
                    self.send(
                        td::request_authentication_password_recovery()
                            .with_extra("auth_password_recovery"),
                    );
                }
                AuthAction::RecoverPassword(code) => {
                    self.auth.set_pending(AuthPending::PasswordRecover);
                    // 恢复后停用两步验证：
                    // 用户可在设置里重新设置密码（空字符串 = 移除密码）。
                    self.send(
                        td::recover_authentication_password(code, String::new(), String::new())
                            .with_extra("auth_password_recover"),
                    );
                }
                AuthAction::RequestQrCode => {
                    // 手动点击二维码区：清掉退避与次数上限，立即重发一次。
                    self.auth.qr_attempts = 0;
                    self.auth.qr_requested_at = None;
                    self.ensure_qr_request();
                }
                AuthAction::GetCountries => {
                    self.auth.countries_requested = true;
                    self.send(td::get_countries().with_extra("auth_countries"));
                }
                AuthAction::ToggleLoginSettings => {
                    // 真正被绘制的是 egui_login_settings（draw_login_settings 只看这个 open）。
                    // 「设置」点了没反应就是这个原因。
                    self.egui_login_settings.toggle(&self.settings);
                    self.login_settings.open = self.egui_login_settings.open;
                    self.login_settings.tab = self.egui_login_settings.tab;
                    if self.egui_login_settings.open {
                        let active = self.accounts.active_id().to_owned();
                        if let Some(record) = self.accounts.record(&active) {
                            self.egui_login_settings.test_dc =
                                record.use_test_dc.unwrap_or(self.settings.advanced.test_dc);
                            self.egui_login_settings.custom_api = record.custom_api;
                            self.egui_login_settings.api_id =
                                record.api_id.map(|id| id.to_string()).unwrap_or_default();
                            self.egui_login_settings.api_hash =
                                record.api_hash.clone().unwrap_or_default();
                        }
                        self.ensure_language_packs();
                    }
                }
                AuthAction::ApplyLanguage {
                    pack_id,
                    native_name,
                } => self.apply_language(pack_id, native_name),
                AuthAction::ApplyApi {
                    test_dc,
                    api_id,
                    api_hash,
                } => {
                    #[cfg(feature = "demo")]
                    if self.mock {
                        crate::ui::components::toast::info(
                            "示例数据构建不会重建 TDLib（设置未写入）",
                        );
                        continue;
                    }
                    let parsed_id = api_id.trim().parse::<i64>().ok().filter(|id| *id > 0);
                    let parsed_hash = {
                        let hash = api_hash.trim();
                        if hash.len() == 32 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
                            Some(hash.to_owned())
                        } else {
                            None
                        }
                    };
                    let (account_id, account_hash) = match (parsed_id, parsed_hash) {
                        (Some(id), Some(hash)) => (Some(id), Some(hash)),
                        (None, None) => (None, None),
                        _ => {
                            crate::ui::components::toast::error(
                                "API ID 与 Hash 必须成对填写，且 Hash 为 32 位十六进制",
                            );
                            continue;
                        }
                    };
                    let active = self.accounts.active_id().to_owned();
                    if let Err(error) =
                        self.accounts
                            .set_tdlib_params(&active, test_dc, account_id, account_hash)
                    {
                        crate::ui::components::toast::error(error);
                        continue;
                    }
                    self.login_settings.open = false;
                    self.egui_login_settings.open = false;
                    self.egui_login_settings.open = false;
                    self.restart_tdlib();
                    crate::ui::components::toast::success("own.common.applied_reconnecting");
                }
                AuthAction::SetDataLocation { path } => {
                    let target = path.as_deref().filter(|p| !p.trim().is_empty());
                    match crate::paths::set_custom_data_dir(target.map(std::path::Path::new)) {
                        Ok(dir) => crate::ui::components::toast::success(format!(
                            "数据目录已设置为 {}，重启应用后生效",
                            dir.display()
                        )),
                        Err(e) => crate::ui::components::toast::error(e),
                    }
                }
                AuthAction::ApplyProxy {
                    mode,
                    kind,
                    host,
                    port,
                    path,
                    secret,
                } => {
                    #[cfg(feature = "demo")]
                    if self.mock {
                        crate::ui::components::toast::info("示例数据构建不会连接代理");
                        continue;
                    }
                    let mode = mode.min(3);
                    self.settings.proxy.mode = mode;
                    self.settings.proxy.kind_index = kind.min(2);
                    self.settings.proxy.host = host.clone();
                    self.settings.proxy.port = if mode == 3 && kind == 2 {
                        "443".to_owned()
                    } else {
                        port.to_string()
                    };
                    self.settings.proxy.path = path.clone();
                    self.settings.proxy.secret = secret.clone();
                    self.settings.proxy.enabled = mode != 2;
                    let applied = self.apply_proxy_config(mode, kind, &host, port, &path, &secret);
                    match mode {
                        2 => crate::ui::components::toast::info("代理已关闭"),
                        0 if applied => crate::ui::components::toast::success(
                            "own.appdata.using_the_system_proxy",
                        ),
                        0 => crate::ui::components::toast::info(
                            "own.appdata.no_system_proxy_found_connected_directly",
                        ),
                        1 if applied => crate::ui::components::toast::success(
                            "own.appdata.using_the_system_proxy",
                        ),
                        1 => crate::ui::components::toast::warning(
                            "own.appdata.no_system_proxy_found_connected_directly",
                        ),
                        _ => crate::ui::components::toast::success("own.appdata.proxy_enabled"),
                    }
                }
                AuthAction::RetryStartup => {
                    #[cfg(feature = "demo")]
                    if self.mock {
                        crate::ui::components::toast::info("示例数据构建没有可重试的 TDLib 客户端");
                        continue;
                    }
                    self.restart_tdlib();
                }
                AuthAction::CancelAddAccount => self.close_add_account(),
                AuthAction::SwitchAccount(id) => {
                    self.login_page.account_menu_open = false;
                    if let Err(error) = self.switch_account(&id) {
                        crate::ui::components::toast::error(error);
                    }
                }
                AuthAction::SwitchToDuplicateAccount(id) => {
                    // 放弃这次登录，转到已经登录的那个账户。
                    //
                    // 只清「添加账户」标记、然后直接切：不走 close_add_account()，那条路径
                    // 会先切回进入前的账户，同一个动作就要切两次（两次投影切换 + 两次闪屏）。
                    // transition_to_account 本来就会清掉 add_account / add_account_prev_id。
                    // 待登录槽位没有登录会话，留着会被下次「添加账户」复用
                    // 我们的槽位本来就是可复用的空壳）。
                    self.auth.duplicate_login = None;
                    self.auth.clear_pending();
                    self.add_account = false;
                    self.add_account_prev_id = None;
                    self.login_settings.open = false;
                    // 目标账户已登录：切过去后 apply_auth_state 会把视图带到主界面。
                    if let Err(error) = self.switch_account(&id) {
                        crate::ui::components::toast::error(error);
                    }
                }
                AuthAction::DismissDuplicateLogin => {
                    self.auth.duplicate_login = None;
                    self.auth.clear_pending();
                }
            }
        }
    }

    /// Android：旧版可能把二维码 login_token 持久化进 TDLib 库，重开后恢复出
    /// WaitOtherDeviceConfirmation；安卓没有扫码入口，不能让用户卡在手机号页。
    /// 清库并重建客户端，期间停在开屏；重建进入 WaitPhoneNumber 后若已有排队号码
    /// （用户刚提交的）会自动补发，重回手机号页时输入框内容也保留。
    #[cfg(target_os = "android")]
    fn recover_android_qr_state(&mut self) {
        if self.android_qr_recovery_attempts >= 2 {
            // 清库重建两次仍回到旧授权态：不再无限重启，明确指出原因。
            self.view = AuthView::Splash;
            self.boot_error = Some(
                "清理旧版扫码登录状态失败：请退出应用后重试；仍失败请在系统设置中清除本应用数据"
                    .to_string(),
            );
            return;
        }
        self.android_qr_recovery_attempts += 1;
        if self.queued_phone.is_none() {
            self.queued_phone = self.auth.phone_e164();
        }
        let queued = self.queued_phone.clone();
        self.view = AuthView::Splash;
        self.splash_start = std::time::Instant::now();
        self.splash_done = false;
        self.boot_error = None;
        self.restart_tdlib_clearing_local_data();
        if let Some(phone) = queued {
            // restart 会重建 AuthSession；号码回填，排队号码本身已由 restart 保留下来。
            self.auth.set_phone_input(&phone);
        }
    }

    /// 本机其它已登录账户的 Telegram user id（扫码登录的 other_user_ids）。
    ///
    /// 只收集同测试 DC 状态、User id 已知的账户。
    /// TDLib 用它避免把「在其它账号上确认登录」推给这些会话。
    fn other_account_user_ids(&self) -> Vec<i64> {
        let active = self.accounts.active_id();
        let use_test_dc = self.tdlib_config().use_test_dc;
        self.accounts()
            .iter()
            .filter(|account| account.logged_in && account.id != active)
            .filter(|account| account.use_test_dc.unwrap_or(false) == use_test_dc)
            .filter_map(|account| account.tg_id)
            .filter(|id| *id != 0)
            .collect()
    }

    /// 号码是否已经在本机另一个已登录账户上使用（重复登录预检）。
    ///
    /// 遍历本机账户
    /// 跳过测试 DC 与当前槽位，双向包含比较号码。命中返回提示数据，调用方弹确认框
    /// 并**不发送** setAuthenticationPhoneNumber。
    fn duplicate_login_for(&self, phone: &str) -> Option<crate::auth::DuplicateLoginPrompt> {
        let active = self.accounts.active_id().to_string();
        // 当前账户还没登录时它没有号码，不参与；已登录（例如从「已登录账户」菜单回到
        // 登录页）时它自己也不该算「重复」。
        let use_test_dc = self.tdlib_config().use_test_dc;
        let duplicate =
            crate::accounts::find_duplicate_account(self.accounts(), phone, use_test_dc, &active)?;
        Some(crate::auth::DuplicateLoginPrompt {
            account_id: duplicate.id,
            account_name: duplicate.name,
            account_subtitle: duplicate.subtitle,
            phone: phone.to_string(),
        })
    }

    /// 真正发送 setAuthenticationPhoneNumber（预检通过或用户已确认）。
    fn push_phone_login(&mut self, phone: &str) {
        self.auth.set_pending(AuthPending::Phone);
        self.send(
            td::set_authentication_phone_number(phone.to_string())
                .settings(login_phone_settings())
                .with_extra("auth_phone"),
        );
    }

    /// 跳过开屏（示例数据构建 / TD_VIEW 直接落到目标页时用）。
    pub(super) fn skip_splash(&mut self) {
        self.splash_done = true;
        self.splash_start = std::time::Instant::now();
    }

    /// 添加账户：有未登录账户就复用它的 TDLib 槽位，否则新建独立 runtime 并进入
    /// 登录流程；原账户 client 保留在 inactive map。
    pub(super) fn open_add_account(&mut self) {
        self.open_add_account_with_params(false, None, None);
    }

    pub(crate) fn open_add_account_with_params(
        &mut self,
        use_test_dc: bool,
        api_id: Option<i64>,
        api_hash: Option<String>,
    ) {
        if self.add_account {
            return;
        }
        let previous = self.accounts.active_id().to_owned();
        // 有未登录账户就复用它的 account id（= 同一个 TDLib 槽位），不再新建。
        let reuse = self.accounts.pending_reuse();
        let candidate = match reuse {
            PendingReuse::CreateNew => None,
            PendingReuse::Active => Some(previous.clone()),
            PendingReuse::Switch(id) => Some(id),
        };
        let Some(candidate) = candidate else {
            let id = match self
                .accounts
                .add_pending_with_params(use_test_dc, api_id, api_hash)
            {
                Ok(id) => id,
                Err(error) => {
                    crate::ui::components::toast::error(format!("创建账户失败: {error}"));
                    return;
                }
            };
            self.transition_to_account(&id, &previous, true);
            self.enter_add_account_login(previous);
            eprintln!("[accounts] 新建待登录账户 {id}");
            return;
        };
        // 参数变了要写回注册表并重建 client：setTdlibParameters 只在
        // WaitTdlibParameters 有效，等下次启动再改会拿旧参数继续登录。
        let params_match = self
            .accounts
            .record(&candidate)
            .map(|account| account.matches_tdlib_params(use_test_dc, api_id, api_hash.as_deref()))
            .unwrap_or(false);
        if !params_match {
            if let Err(error) =
                self.accounts
                    .set_tdlib_params(&candidate, use_test_dc, api_id, api_hash)
            {
                crate::ui::components::toast::error(format!("更新账户参数失败: {error}"));
                return;
            }
            self.rebuild_pending_runtime(&candidate);
        }
        if candidate != previous {
            if let Err(error) = self.switch_account(&candidate) {
                crate::ui::components::toast::error(format!("切换账户失败: {error}"));
                return;
            }
        }
        self.enter_add_account_login(previous);
        eprintln!("[accounts] 复用待登录账户 {candidate}");
        self.remove_stale_pending_accounts(&candidate);
    }

    /// 取消添加账户：切回进入前的账户并恢复其独立 TDLib 会话。
    pub(super) fn close_add_account(&mut self) {
        let previous = self.add_account_prev_id.take();
        self.add_account = false;
        self.login_settings.open = false;
        if let Some(previous) = previous {
            if let Err(error) = self.switch_account(&previous) {
                crate::ui::components::toast::error(format!("返回原账户失败: {error}"));
            }
            return;
        }
        self.settings_page = SettingsPage::Advanced;
        self.view = AuthView::Main;
    }

    /// 进入「添加账户」的登录页：记录返回目标、打开登录视图并刷新国家区号。
    fn enter_add_account_login(&mut self, previous: String) {
        self.add_account_prev_id = Some(previous);
        self.add_account = true;
        self.view = AuthView::Login;
        if self.mock {
            crate::ui::components::toast::info("演示模式：登录页为预览，不会真的登录");
        } else {
            self.dispatch_auth_actions(vec![AuthAction::GetCountries]);
        }
    }

    /// 复用待登录账户时把它的 TDLib 参数换成新值：只有重建 client 才会重新提交
    /// setTdlibParameters。活动账户走 restart_tdlib；常驻的非活动账户先按
    /// shutdown_runtime 关掉，随后 switch_account 会按新参数重新创建。
    fn rebuild_pending_runtime(&mut self, id: &str) {
        if self.mock {
            return;
        }
        if id == self.accounts.active_id() {
            self.restart_tdlib();
            return;
        }
        let Some(dir) = self.accounts.account_dir(id) else {
            return;
        };
        if let Some(runtime) = self.inactive_tdlib.remove(id) {
            Self::shutdown_runtime(runtime, false, &dir);
            eprintln!("[accounts] 待登录账户 {id} 的 client 已关闭，将按新参数重建");
        }
    }

    /// 复用某个待登录账户后清掉其它残留的未登录账户：它们没有登录会话，留着
    /// 只会在账户切换器里显示多个「未登录账户」。失败只记日志，不影响这次添加。
    fn remove_stale_pending_accounts(&mut self, keep_id: &str) {
        let active = self.accounts.active_id().to_string();
        let previous = self.add_account_prev_id.clone();
        let stale: Vec<String> = self
            .accounts
            .stale_pending_ids(keep_id)
            .into_iter()
            .filter(|id| id.as_str() != active)
            .filter(|id| Some(id.as_str()) != previous.as_deref())
            .collect();
        for id in stale {
            match self.remove_inactive_account(&id) {
                Ok(()) => eprintln!("[accounts] 已清理残留未登录账户 {id}"),
                Err(error) => eprintln!("[accounts] 清理残留未登录账户 {id} 失败: {error}"),
            }
        }
    }
}

/// setAuthenticationPhoneNumber 的默认 settings（与JSON 兼容路径 字面量语义一致）。
fn login_phone_settings() -> td::PhoneNumberAuthenticationSettings {
    td::PhoneNumberAuthenticationSettings::phoneNumberAuthenticationSettings {
        allow_flash_call: false,
        allow_missed_call: false,
        is_current_phone_number: false,
        has_unknown_phone_number: false,
        allow_sms_retriever_api: false,
        firebase_authentication_settings: None,
        authentication_tokens: Vec::new(),
    }
}
