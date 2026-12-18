//! Settings <-> TDLib bridge.
//!
//! Requests are keyed with settings: prefixes. Responses land in App::server and are
//! projected into the view fields consumed by the settings pages. Actions are also
//! sent from here so pages never build TDLib JSON themselves.

use super::*;
use crate::data::settings_page::SettingsPage;
use crate::settings::server::{self as srv, PrivacyRules};
use crate::settings::{AutoDelete, BlockedUser, FolderEntry, Visibility};
use crate::tdlib::api::{td_api as td, TdRequest};
use crate::ui::pages::settings_page::SettingsCommand;

pub const PRIVACY_SETTINGS: [&str; 12] = [
    "userPrivacySettingShowPhoneNumber",
    "userPrivacySettingShowStatus",
    "userPrivacySettingShowProfilePhoto",
    "userPrivacySettingShowBio",
    "userPrivacySettingShowBirthdate",
    "userPrivacySettingShowProfileAudio",
    "userPrivacySettingShowLinkInForwardedMessages",
    "userPrivacySettingAllowCalls",
    "userPrivacySettingAutosaveGifts",
    "userPrivacySettingAllowPrivateVoiceAndVideoNoteMessages",
    "userPrivacySettingAllowUnpaidMessages",
    "userPrivacySettingAllowChatInvites",
];

const PRIVACY_PHONE_FIND: &str = "userPrivacySettingAllowFindingByPhoneNumber";
const PRIVACY_P2P_CALLS: &str = "userPrivacySettingAllowPeerToPeerCalls";

/// TDLib 构造器名字符串 → 隐私设置类枚举（PRIVACY_SETTINGS 常量共享同一份名字）。
fn privacy_setting(name: &str) -> td::UserPrivacySetting {
    use td::UserPrivacySetting as Setting;
    match name {
        "userPrivacySettingShowPhoneNumber" => Setting::userPrivacySettingShowPhoneNumber,
        "userPrivacySettingShowStatus" => Setting::userPrivacySettingShowStatus,
        "userPrivacySettingShowProfilePhoto" => Setting::userPrivacySettingShowProfilePhoto,
        "userPrivacySettingShowBio" => Setting::userPrivacySettingShowBio,
        "userPrivacySettingShowBirthdate" => Setting::userPrivacySettingShowBirthdate,
        "userPrivacySettingShowProfileAudio" => Setting::userPrivacySettingShowProfileAudio,
        "userPrivacySettingShowLinkInForwardedMessages" => {
            Setting::userPrivacySettingShowLinkInForwardedMessages
        }
        "userPrivacySettingAllowCalls" => Setting::userPrivacySettingAllowCalls,
        "userPrivacySettingAutosaveGifts" => Setting::userPrivacySettingAutosaveGifts,
        "userPrivacySettingAllowPrivateVoiceAndVideoNoteMessages" => {
            Setting::userPrivacySettingAllowPrivateVoiceAndVideoNoteMessages
        }
        "userPrivacySettingAllowUnpaidMessages" => Setting::userPrivacySettingAllowUnpaidMessages,
        "userPrivacySettingAllowChatInvites" => Setting::userPrivacySettingAllowChatInvites,
        "userPrivacySettingAllowFindingByPhoneNumber" => {
            Setting::userPrivacySettingAllowFindingByPhoneNumber
        }
        _ => Setting::userPrivacySettingAllowPeerToPeerCalls,
    }
}

/// 通知作用域构造器名 → 枚举（只用于本文件加载/提交通知设置）。
fn notification_scope(name: &str) -> td::NotificationSettingsScope {
    use td::NotificationSettingsScope as Scope;
    match name {
        "notificationSettingsScopePrivateChats" => Scope::notificationSettingsScopePrivateChats,
        "notificationSettingsScopeGroupChats" => Scope::notificationSettingsScopeGroupChats,
        _ => Scope::notificationSettingsScopeChannelChats,
    }
}

/// 交易方向构造器名 → 枚举（只用于本文件钱包/星币流水加载）。
fn transaction_direction(name: &str) -> td::TransactionDirection {
    match name {
        "transactionDirectionOutgoing" => td::TransactionDirection::transactionDirectionOutgoing,
        _ => td::TransactionDirection::transactionDirectionIncoming,
    }
}

/// 存储统计里的文件类型构造器名 → 枚举（optimizeStorage 需要 typed 列表）。
fn file_type_from_name(name: &str) -> Option<td::FileType> {
    use td::FileType as T;
    Some(match name {
        "fileTypeAnimation" => T::fileTypeAnimation,
        "fileTypeAudio" => T::fileTypeAudio,
        "fileTypeDocument" => T::fileTypeDocument,
        "fileTypeLivePhotoVideo" => T::fileTypeLivePhotoVideo,
        "fileTypeNone" => T::fileTypeNone,
        "fileTypeNotificationSound" => T::fileTypeNotificationSound,
        "fileTypePhoto" => T::fileTypePhoto,
        "fileTypePhotoStory" => T::fileTypePhotoStory,
        "fileTypeProfilePhoto" => T::fileTypeProfilePhoto,
        "fileTypeSecret" => T::fileTypeSecret,
        "fileTypeSecretThumbnail" => T::fileTypeSecretThumbnail,
        "fileTypeSecure" => T::fileTypeSecure,
        "fileTypeSelfDestructingLivePhotoVideo" => T::fileTypeSelfDestructingLivePhotoVideo,
        "fileTypeSelfDestructingPhoto" => T::fileTypeSelfDestructingPhoto,
        "fileTypeSelfDestructingVideo" => T::fileTypeSelfDestructingVideo,
        "fileTypeSelfDestructingVideoNote" => T::fileTypeSelfDestructingVideoNote,
        "fileTypeSelfDestructingVoiceNote" => T::fileTypeSelfDestructingVoiceNote,
        "fileTypeSticker" => T::fileTypeSticker,
        "fileTypeThumbnail" => T::fileTypeThumbnail,
        "fileTypeUnknown" => T::fileTypeUnknown,
        "fileTypeVideo" => T::fileTypeVideo,
        "fileTypeVideoNote" => T::fileTypeVideoNote,
        "fileTypeVideoStory" => T::fileTypeVideoStory,
        "fileTypeVoiceNote" => T::fileTypeVoiceNote,
        "fileTypeWallpaper" => T::fileTypeWallpaper,
        _ => return None,
    })
}

impl App {
    pub(crate) fn ensure_settings_page_data(&mut self) {
        if self.view != AuthView::Main || self.mock {
            return;
        }
        let page = self.settings_page;
        let key = page_key(page);
        if !self.server.loads.can_load(key, self.clock) {
            return;
        }
        if matches!(
            page,
            SettingsPage::Home
                | SettingsPage::Appearance
                | SettingsPage::Theme
                | SettingsPage::Wallpaper
                | SettingsPage::Language
                | SettingsPage::Translate
                | SettingsPage::Ai
                | SettingsPage::AiConversations
                | SettingsPage::AiTools
                | SettingsPage::AiTakeover
        ) {
            return;
        }
        self.server.loads.mark_loading(key, self.clock);
        self.load_settings_page(page);
        if self.server.loads.is_loading(key) && self.server.loads.pending(key) == 0 {
            self.server.loads.mark_loaded(key);
        }
    }

    fn load_settings_page(&mut self, page: SettingsPage) {
        match page {
            SettingsPage::EditProfile => self.load_settings_profile(),
            SettingsPage::Privacy => self.load_settings_privacy(),
            SettingsPage::Notifications => self.load_settings_notifications(),
            SettingsPage::Devices => self.load_settings_sessions(),
            SettingsPage::Folders | SettingsPage::FolderEdit => self.load_settings_folders(),
            SettingsPage::Storage | SettingsPage::StorageDetail => self.load_settings_storage(),
            SettingsPage::Proxy => self.load_settings_proxies(),
            SettingsPage::Wallet => self.load_settings_wallet(),
            SettingsPage::Stars => self.load_settings_stars(),
            SettingsPage::GramRevenue => self.load_settings_revenue(),
            #[cfg(debug_assertions)]
            SettingsPage::Advanced | SettingsPage::Developer => self.load_settings_advanced(),
            #[cfg(not(debug_assertions))]
            SettingsPage::Advanced => self.load_settings_advanced(),
            _ => {}
        }
    }

    fn settings_request(&mut self, key: &str, priority: Priority, request: impl Into<TdRequest>) {
        let queue_key = format!("settings:{key}");
        let queued = self.queue.push(queue_key.clone(), priority, request);
        let is_action = is_settings_action_key(key);
        if is_action {
            if !queued && !self.queue.contains(&queue_key) {
                self.handle_settings_error(&queue_key, "请求队列繁忙，请稍后重试", 429);
            }
            return;
        }
        if let Some(page) = settings_page_for_key(key) {
            let page_key = page_key(page);
            if queued || self.queue.contains(&queue_key) {
                self.server.loads.note_request(page_key, key);
            } else if self.server.loads.is_loading(page_key) {
                self.server.loads.mark_failed(
                    page_key,
                    "请求队列繁忙，请稍后重试".to_owned(),
                    self.clock + 3.0,
                );
            }
        }
    }

    fn load_settings_profile(&mut self) {
        // 手机号 / 用户名只在 user 对象上（当前 schema 的 userFullInfo 没有 phone_number），
        // 账户注册表里的缓存也可能缺字段：每次进入编辑资料页都补一次 getMe。
        self.settings_request("me", Priority::High, td::get_me());
        // 候选频道要拿 chat 详情（标题 / 头像）才有得画，先亮加载态；回包见
        // `"chats" if key == "personal_chats"` 分支。
        self.settings.account_extra.personal_chats_loading = true;
        self.settings_request(
            "personal_chats",
            Priority::Normal,
            td::get_suitable_personal_chats(),
        );
        if let Some(me) = self.self_user_id {
            self.settings_request("full", Priority::High, td::get_user_full_info(me));
        }
        self.request_phone_info();
    }

    /// 手机号格式化：TDLib `getPhoneNumberInfo` 返回权威的本地化分组格式
    /// （用的就是同一个接口）。
    ///
    /// 号码还没拿到（`getMe` 未回包）时不发请求：`user` 回包分支会再调一次。
    fn request_phone_info(&mut self) {
        let phone = self.server.profile.phone.trim();
        if phone.is_empty() || self.server.profile.phone_info.is_some() {
            return;
        }
        self.settings_request(
            "phone_info",
            Priority::Normal,
            td::get_phone_number_info(phone.to_string()),
        );
    }

    fn load_settings_privacy(&mut self) {
        for setting in PRIVACY_SETTINGS
            .iter()
            .copied()
            .chain([PRIVACY_PHONE_FIND, PRIVACY_P2P_CALLS])
        {
            self.settings_request(
                &format!("privacy:{setting}"),
                Priority::High,
                td::get_user_privacy_setting_rules(privacy_setting(setting)),
            );
        }
        self.settings_request(
            "blocked",
            Priority::High,
            td::get_blocked_message_senders(td::BlockList::blockListMain, 0, 100),
        );
        self.settings_request("password", Priority::High, td::get_password_state());
        self.settings_request("ttl", Priority::Normal, td::get_account_ttl());
        self.settings_request(
            "auto_delete",
            Priority::Normal,
            td::get_default_message_auto_delete_time(),
        );
        self.settings_request(
            "read_date",
            Priority::Normal,
            td::get_read_date_privacy_settings(),
        );
        // 「设备」行显示活动会话数：隐私页也拉一次，设备页加载时队列按 key 去重。
        self.settings_request("sessions", Priority::High, td::get_active_sessions());
        for option in [
            "can_ignore_sensitive_content_restrictions",
            "ignore_sensitive_content_restrictions",
            "can_set_new_chat_privacy_settings",
        ] {
            self.settings_request(
                &format!("option:{option}"),
                Priority::Normal,
                td::get_option(option.to_owned()),
            );
        }
    }

    fn load_settings_notifications(&mut self) {
        for (index, scope) in [
            "notificationSettingsScopePrivateChats",
            "notificationSettingsScopeGroupChats",
            "notificationSettingsScopeChannelChats",
        ]
        .iter()
        .enumerate()
        {
            self.settings_request(
                &format!("scope:{index}"),
                Priority::High,
                td::get_scope_notification_settings(notification_scope(scope)),
            );
        }
        for option in [
            "notification_group_count_max",
            "notification_group_size_max",
        ] {
            self.settings_request(
                &format!("option:{option}"),
                Priority::Normal,
                td::get_option(option.to_owned()),
            );
        }
    }

    fn load_settings_sessions(&mut self) {
        self.settings_request("sessions", Priority::High, td::get_active_sessions());
    }

    fn load_settings_folders(&mut self) {
        let ids: Vec<i32> = self.chat_folders.iter().map(|folder| folder.id).collect();
        for id in ids {
            self.settings_request(
                &format!("folder:{id}"),
                Priority::Normal,
                td::get_chat_folder(id),
            );
            if self
                .server
                .folders
                .folders
                .iter()
                .find(|folder| folder.id == id)
                .map(|folder| folder.is_shareable || folder.has_invite_links)
                .unwrap_or(false)
            {
                self.settings_request(
                    &format!("folder_links:{id}"),
                    Priority::Normal,
                    td::get_chat_folder_invite_links(id),
                );
            }
        }
    }

    fn load_settings_storage(&mut self) {
        self.settings_request(
            "storage_fast",
            Priority::High,
            td::get_storage_statistics_fast(),
        );
        self.settings_request("storage", Priority::Normal, td::get_storage_statistics(25));
        self.settings_request("network", Priority::Low, td::get_network_statistics(false));
        self.settings_request(
            "auto_download",
            Priority::Normal,
            td::get_auto_download_settings_presets(),
        );
    }

    fn load_settings_proxies(&mut self) {
        self.settings_request("proxies", Priority::High, td::get_proxies());
        self.settings_request(
            "option:enabled_proxy_id",
            Priority::Normal,
            td::get_option("enabled_proxy_id".to_owned()),
        );
    }

    /// Gram 法币估值汇率（TDLib 选项 `million_gram_to_usd_rate` ÷ 1e6 = 美元 / Gram）。
    ///
    /// 资料页钱包大卡不经过设置页，打开自己的资料时要单独补一次；钱包页加载时也刷新一遍。
    /// 回包走 `apply_option` 写进 `settings.wallet_extra.revenue_usd_rate`。
    pub(super) fn request_gram_usd_rate(&mut self) {
        self.settings_request(
            "option:million_gram_to_usd_rate",
            Priority::Low,
            td::get_option("million_gram_to_usd_rate".to_string()),
        );
    }

    fn load_settings_wallet(&mut self) {
        self.server.wallet.generation = self.server.wallet.generation.wrapping_add(1);
        let generation = self.server.wallet.generation;
        self.server.wallet.transactions.clear();
        self.server.wallet.incoming_next_offset.clear();
        self.server.wallet.outgoing_next_offset.clear();
        self.server.wallet.incoming_loaded = false;
        self.server.wallet.outgoing_loaded = false;
        self.project_wallet();
        // 卡面法币估值要用汇率（与 Gram 收入页同一个选项）。
        self.request_gram_usd_rate();
        self.settings_request("wallet_load", Priority::High, td::load_ton_wallet_state());
        for (direction, name) in [
            ("transactionDirectionIncoming", "in"),
            ("transactionDirectionOutgoing", "out"),
        ] {
            self.settings_request(
                &format!("wallet_txs_{name}:{generation}"),
                Priority::High,
                td::get_ton_wallet_transactions(String::new(), 20)
                    .direction(transaction_direction(direction)),
            );
        }
        self.settings_request(
            "wallet_nfts",
            Priority::Normal,
            td::get_ton_wallet_nfts(String::new(), 20),
        );
        self.settings_request(
            "option:can_use_ton_wallet",
            Priority::Normal,
            td::get_option("can_use_ton_wallet".to_owned()),
        );
        // 转账最小额 / 免手续费最小额：校验用（单位 nanogram，见 parse_gram_nanograms）。
        // 页面加载时取一次；没拿到就按 0 处理（不额外拦截），TDLib 侧仍会自己拒绝。
        for option in [
            "ton_wallet_transfer_amount_min",
            "ton_wallet_gasless_transfer_amount_min",
        ] {
            self.settings_request(
                &format!("option:{option}"),
                Priority::Low,
                td::get_option(option.to_owned()),
            );
        }
    }

    fn load_settings_stars(&mut self) {
        if self.self_user_id.is_none() {
            self.settings_request("stars_me", Priority::High, td::get_me());
            return;
        }
        let me = self.self_user_id.unwrap_or(0);
        self.server.stars.generation = self.server.stars.generation.wrapping_add(1);
        let generation = self.server.stars.generation;
        self.server.stars.transactions.clear();
        self.server.stars.incoming_next_offset.clear();
        self.server.stars.outgoing_next_offset.clear();
        self.server.stars.incoming_loaded = false;
        self.server.stars.outgoing_loaded = false;
        self.project_stars();
        for (direction, name) in [
            ("transactionDirectionIncoming", "in"),
            ("transactionDirectionOutgoing", "out"),
        ] {
            self.settings_request(
                &format!("stars_txs_{name}:{generation}"),
                Priority::High,
                td::get_star_transactions(
                    td::MessageSender::messageSenderUser { user_id: me },
                    String::new(),
                    String::new(),
                    20,
                )
                .direction(transaction_direction(direction)),
            );
        }
        self.settings_request(
            "stars_options",
            Priority::Normal,
            td::get_star_payment_options(),
        );
        self.settings_request(
            "option:million_gram_to_usd_rate",
            Priority::Low,
            td::get_option("million_gram_to_usd_rate".to_owned()),
        );
        for option in [
            "star_withdrawal_count_min",
            "star_withdrawal_count_max",
            "star_top_up_disabled",
        ] {
            self.settings_request(
                &format!("option:{option}"),
                Priority::Low,
                td::get_option(option.to_owned()),
            );
        }
    }

    fn load_settings_revenue(&mut self) {
        if self.self_user_id.is_none() {
            self.settings_request("revenue_me", Priority::High, td::get_me());
            return;
        }
        let me = self.self_user_id.unwrap_or(0);
        self.settings_request(
            "revenue",
            Priority::High,
            td::get_star_revenue_statistics(
                td::MessageSender::messageSenderUser { user_id: me },
                crate::theme::is_dark(),
            ),
        );
        self.settings_request(
            "revenue_ton",
            Priority::Normal,
            td::get_ton_transactions(String::new(), 20)
                .direction(td::TransactionDirection::transactionDirectionIncoming),
        );
    }

    fn load_settings_advanced(&mut self) {
        for option in [
            "version",
            "commit_hash",
            "online",
            "using_proxy",
            "message_text_length_max",
            "notification_group_count_max",
            "chat_filter_include_archived",
            "translate_text_length_max",
            "use_storage_optimizer",
        ] {
            self.settings_request(
                &format!("option:{option}"),
                Priority::Low,
                td::get_option(option.to_owned()),
            );
        }
        self.settings_request(
            "advanced_network",
            Priority::Low,
            td::get_network_statistics(false),
        );
    }

    pub(super) fn handle_settings_response(
        &mut self,
        kind: &str,
        extra: &str,
        update: &Value,
    ) -> bool {
        let Some(key) = extra.strip_prefix("settings:") else {
            return false;
        };
        let handled = match kind {
            "user" if key == "stars_me" || key == "revenue_me" => {
                let payload = update.get("user").unwrap_or(update);
                if let Some(user) = UserInfo::from_json(payload) {
                    self.self_user_id = Some(user.id);
                    self.server.profile.apply_user(payload);
                    let page = if key == "stars_me" {
                        SettingsPage::Stars
                    } else {
                        SettingsPage::GramRevenue
                    };
                    self.refresh_settings_page(page);
                }
                true
            }
            "user" if key == "me" => {
                let payload = update.get("user").unwrap_or(update);
                if let Some(user) = UserInfo::from_json(payload) {
                    self.self_user_id = Some(user.id);
                    self.self_photo = user.photo.clone();
                    self.server.profile.apply_user(payload);
                    self.project_profile();
                    self.sync_own_profile_page();
                    let me = user.id;
                    self.settings_request("full", Priority::High, td::get_user_full_info(me));
                    // 手机号在 user 回包里：拿到了才能问它的本地化格式（见 request_phone_info）。
                    self.request_phone_info();
                }
                true
            }
            // 手机号格式化信息（`getPhoneNumberInfo`）：只用于展示，拿不到就回落原始号码。
            "phoneNumberInfo" if key == "phone_info" => {
                self.server.profile.phone_info = srv::PhoneInfo::from_json(update);
                self.project_profile();
                true
            }
            "userFullInfo" => {
                let full = update.get("user_full_info").unwrap_or(update);
                self.server.profile.apply_full(full);
                self.project_profile();
                if self.server.profile.has_business && !self.server.profile.business_bot_loaded {
                    self.settings_request(
                        "business_bot",
                        Priority::Normal,
                        td::get_business_connected_bot(),
                    );
                }
                true
            }
            // getBusinessConnectedBot 的回包类型是 businessConnectedBotInfo（bot 在子对象里），
            // 永远是 false → 每次 userFullInfo 回包都重发一次 getBusinessConnectedBot；
            // 未绑定业务账号时 TDLib 固定回 404，于是每次进编辑资料页都弹「加载设置失败」。
            "businessConnectedBotInfo" | "businessConnectedBot" if key == "business_bot" => {
                self.server.profile.business_bot_loaded = true;
                self.server.profile.business_bot_user_id = business_bot_user_id_from_json(update);
                self.server.profile.business_bot = None;
                self.project_profile();
                true
            }
            "user" if key == "business_bot_user" => {
                let payload = update.get("user").unwrap_or(update);
                if let Some(user) = UserInfo::from_json(payload) {
                    self.users.insert(user.id, user);
                    self.project_profile();
                }
                true
            }
            "userPrivacySettingRules" => {
                if let Some(setting) = key.strip_prefix("privacy:") {
                    let setting = PRIVACY_SETTINGS
                        .iter()
                        .copied()
                        .chain([PRIVACY_PHONE_FIND, PRIVACY_P2P_CALLS])
                        .find(|candidate| *candidate == setting);
                    if let Some(setting) = setting {
                        self.server
                            .privacy
                            .rules
                            .insert(setting, PrivacyRules::from_json(update));
                        self.server.privacy.loaded = true;
                        self.project_privacy();
                    }
                }
                true
            }
            "messageSenders" if key == "blocked" => {
                let mut senders = srv::parse_blocked_senders(update);
                for sender in &mut senders {
                    if sender.name.is_empty() {
                        if let Some(name) = self.sender_name(sender.id, sender.is_chat) {
                            sender.name = name;
                        }
                    }
                    if sender.name.is_empty() {
                        self.request_sender(sender.id, sender.is_chat);
                    }
                }
                self.server.privacy.blocked_total = srv::parse_blocked_total(update);
                self.server.privacy.blocked = senders;
                self.server.privacy.loaded = true;
                self.project_privacy();
                true
            }
            // 两步验证认证门禁的回包：`getRecoveryEmailAddress` 返回
            // { password_state, recovery_email_address }，密码正确才会走到这里。
            "recoveryEmailAddress" if key == "act:password_check" => {
                if let Some(state) = update.get("password_state") {
                    self.server.privacy.password = srv::PasswordSnapshot::from_json(state);
                    self.settings.security_extra.two_step_hint =
                        self.server.privacy.password.hint.clone();
                    self.settings.security_extra.login_email_pattern =
                        self.server.privacy.password.login_email_pattern.clone();
                }
                if let Some(mail) = update.get("recovery_email_address").and_then(Value::as_str) {
                    if !mail.trim().is_empty() {
                        self.settings.security_extra.two_step_email = mail.to_string();
                    }
                }
                // 记下「已验证」的密码：后续改密码 / 改邮箱 / 停用都用它当 old。
                self.settings
                    .security_extra
                    .two_step_verified
                    .clone_from(&self.settings.security_extra.two_step_current);
                self.settings.security_extra.two_step_error.clear();
                true
            }
            // 恢复邮箱：服务端返回 recoveryEmailAddressCodeInfo（已发验证码）或 recoveryEmailAddress
            "recoveryEmailAddressCodeInfo" | "recoveryEmailAddress" => {
                if let Some(pattern) = update
                    .get("recovery_email_address_pattern")
                    .and_then(Value::as_str)
                {
                    self.settings.security_extra.login_email_pattern = pattern.to_string();
                }
                if let Some(info) = update.get("recovery_email_address_code_info") {
                    self.settings.security_extra.login_email_pattern = info
                        .get("recovery_email_address_pattern")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                }
                true
            }
            "passwordState" if key == "password" || key == "act:password" => {
                self.server.privacy.password = srv::PasswordSnapshot::from_json(update);
                self.settings.security_extra.login_email_pattern =
                    self.server.privacy.password.login_email_pattern.clone();
                self.settings.security_extra.two_step_hint =
                    self.server.privacy.password.hint.clone();
                self.settings.security_extra.two_step_email =
                    self.server.privacy.password.login_email_pattern.clone();
                self.settings.privacy.two_step = self.server.privacy.password.has_password;
                true
            }
            "accountTtl" if key == "ttl" => {
                self.server.privacy.account_ttl_days = Some(srv::parse_account_ttl_days(update));
                if let Some(days) = self.server.privacy.account_ttl_days {
                    self.settings.security_extra.account_ttl_days = days;
                }
                true
            }
            "messageAutoDeleteTime" if key == "auto_delete" => {
                let seconds = srv::parse_auto_delete_seconds(update);
                self.server.privacy.auto_delete_seconds = Some(seconds);
                self.settings.privacy.auto_delete = auto_delete_from_seconds(seconds);
                true
            }
            "readDatePrivacySettings" if key == "read_date" => {
                let show = update
                    .get("show_read_date")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                self.server.privacy.show_read_date = Some(show);
                self.settings.security_extra.hide_read_time = !show;
                true
            }
            "sessions" if key == "sessions" => {
                self.server.sessions = srv::parse_sessions(update);
                self.project_sessions();
                true
            }
            "chat" if key.starts_with("privacy_search:") => {
                let rest = key.trim_start_matches("privacy_search:");
                let mut parts = rest.split(':');
                let index = parts
                    .next()
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0);
                let always = parts.next().map(|v| v == "1").unwrap_or(false);
                let chat = update.get("chat").unwrap_or(update);
                if let Some(user_id) = srv::chat_private_user_id(chat) {
                    if user_id != 0 {
                        if let Some(exception) = self
                            .settings
                            .security_extra
                            .privacy_exceptions
                            .get_mut(index)
                        {
                            let ids = if always {
                                &mut exception.always_ids
                            } else {
                                &mut exception.never_ids
                            };
                            if !ids.contains(&user_id) {
                                ids.push(user_id);
                            }
                        }
                        self.apply_privacy_exception(index);
                        crate::ui::components::toast::success("隐私例外已提交");
                    }
                } else {
                    crate::ui::components::toast::warning("当前只支持把用户加入隐私例外");
                }
                true
            }
            "chats" if key == "personal_chats" => {
                // getSuitablePersonalChats 只返回**自己有权限**的公开频道 id；界面没有
                // 手输用户名的入口，所以这里是候选表的唯一来源。
                let ids = update
                    .get("chat_ids")
                    .and_then(Value::as_array)
                    .map(|ids| ids.iter().filter_map(Value::as_i64).collect::<Vec<_>>())
                    .unwrap_or_default();
                self.settings
                    .account_extra
                    .reset_personal_chat_candidates(&ids);
                // 有 chat 缓存的直接填标题 / 头像，其余逐个 getChat 补详情
                // （对每个 id 都 await ensureChat）。
                for id in &ids {
                    if self.chats.get(*id).is_some() {
                        // 走 refresh：顺便补订阅者数量（getSupergroupFullInfo）。
                        self.refresh_personal_chat_candidate(*id);
                    } else {
                        self.queue.push(
                            format!("getChat:{id}"),
                            Priority::Normal,
                            td::get_chat(*id),
                        );
                    }
                }
                // 请求本身已回包：加载态结束。个别 id 的 getChat 还没回来时行先按
                // 「频道 <id>」占位，回包后同一条记录被覆盖（不会卡住加载态）。
                self.settings.account_extra.personal_chats_loading = false;
                true
            }
            "supergroupFullInfo" if key.starts_with("personal_chat_subs:") => {
                // getSupergroupFullInfo 回包：member_count 即频道订阅者数量（频道名下方展示）。
                if let Some(chat_id) = key
                    .strip_prefix("personal_chat_subs:")
                    .and_then(|rest| rest.parse::<i64>().ok())
                {
                    let count = update
                        .get("member_count")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                        .clamp(0, i32::MAX as i64) as i32;
                    self.settings
                        .account_extra
                        .apply_personal_chat_subscribers(chat_id, count);
                }
                true
            }
            "chat" if key == "act:business_bot_search" => {
                let chat = update.get("chat").unwrap_or(update);
                match srv::chat_private_user_id(chat) {
                    Some(user_id) if user_id != 0 => self.set_business_bot_user(user_id),
                    _ => crate::ui::components::toast::warning("请选择有效的 Bot 用户名"),
                }
                true
            }
            "chat" if key == "act:block_search" => {
                let chat = update.get("chat").unwrap_or(update);
                match srv::chat_private_user_id(chat) {
                    Some(user_id) if user_id != 0 => {
                        self.block_sender(user_id);
                        crate::ui::components::toast::success("已提交屏蔽请求");
                    }
                    Some(_) => {
                        crate::ui::components::toast::warning("未找到该用户");
                    }
                    None => {
                        let chat_id = srv::chat_id(chat).unwrap_or(0);
                        if chat_id != 0 {
                            self.block_chat(chat_id);
                            crate::ui::components::toast::success("已提交屏蔽请求");
                        }
                    }
                }
                true
            }
            "chatFolderInfo" => {
                if let Some(id) = chat_folder_info_id(update) {
                    self.settings_request(
                        &format!("folder:{id}"),
                        Priority::Normal,
                        td::get_chat_folder(id),
                    );
                }
                true
            }
            "chatFolder" => {
                if let Some(id) = key.strip_prefix("folder:") {
                    if let Ok(id) = id.parse::<i32>() {
                        self.server.folders.details.insert(id, update.clone());
                        if let Some(folder) =
                            self.server.folders.folders.iter_mut().find(|f| f.id == id)
                        {
                            apply_folder_detail(folder, update);
                        }
                        self.project_folders();
                        self.request_folder_count(id);
                    }
                }
                true
            }
            "chatFolderInviteLinks" => {
                if let Some(id) = key
                    .strip_prefix("folder_links:")
                    .and_then(|id| id.parse::<i32>().ok())
                {
                    let links: Vec<String> = update
                        .get("invite_links")
                        .and_then(Value::as_array)
                        .map(|links| {
                            links
                                .iter()
                                .filter_map(|link| link.get("invite_link").and_then(Value::as_str))
                                .filter(|invite_link| !invite_link.is_empty())
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default();
                    self.server.folders.invite_links.insert(id, links);
                    if let Some(folder) = self
                        .server
                        .folders
                        .folders
                        .iter_mut()
                        .find(|folder| folder.id == id)
                    {
                        folder.has_invite_links = self
                            .server
                            .folders
                            .invite_links
                            .get(&id)
                            .map(|links| !links.is_empty())
                            .unwrap_or(false);
                    }
                    self.project_folders();
                }
                true
            }
            "chatFolderInviteLink" => {
                if let Some(id) = key
                    .strip_prefix("folder_link_create:")
                    .and_then(|id| id.parse::<i32>().ok())
                {
                    self.settings_request(
                        &format!("folder_links:{id}"),
                        Priority::Normal,
                        td::get_chat_folder_invite_links(id),
                    );
                }
                true
            }
            "count" => {
                if let Some(id) = key.strip_prefix("folder_count:") {
                    if let Ok(id) = id.parse::<i32>() {
                        if let Some(folder) =
                            self.server.folders.folders.iter_mut().find(|f| f.id == id)
                        {
                            folder.chats = srv::parse_count(update).max(0) as usize;
                            self.project_folders();
                        }
                    }
                }
                true
            }
            "storageStatisticsFast" => {
                self.server.storage.fast = srv::parse_storage_fast(update);
                self.project_storage();
                true
            }
            "storageStatistics" => {
                self.server.storage.stats = srv::parse_storage_stats(update);
                self.project_storage();
                true
            }
            "networkStatistics" => {
                self.server.storage.network = srv::parse_network(update);
                true
            }
            "autoDownloadSettingsPresets" => {
                self.server.storage.auto_download = srv::parse_auto_download_presets(update);
                self.server.storage.auto_download_loaded = true;
                self.project_storage();
                true
            }
            "addedProxies" if key == "proxies" => {
                self.server.proxies.list = srv::parse_proxies(update);
                self.server.proxies.loaded = true;
                self.project_proxies();
                true
            }
            "addedProxy" => {
                self.settings_request("proxies", Priority::Normal, td::get_proxies());
                true
            }
            "tonWalletState" if key == "wallet_load" => {
                self.server.wallet.unavailable = false;
                let state = update.get("state").unwrap_or(update);
                self.server.wallet.state = srv::WalletState::from_json(state);
                self.project_wallet();
                true
            }
            "tonWalletTransactions" if key.starts_with("wallet_txs_") => {
                let Some(generation) = key
                    .rsplit(':')
                    .next()
                    .and_then(|value| value.parse::<u64>().ok())
                else {
                    return true;
                };
                if generation != self.server.wallet.generation {
                    return true;
                }
                let (gram_amount, mut txs, next) = srv::parse_ton_transactions(update);
                let outgoing = key.contains("_out");
                let more = key.contains("_more_");
                if outgoing {
                    for tx in &mut txs {
                        tx.amount = -tx.amount.abs();
                    }
                }
                self.server.wallet.state.gram_amount =
                    gram_amount.max(self.server.wallet.state.gram_amount);
                if more {
                    self.server.wallet.transactions.extend(txs);
                    self.server
                        .wallet
                        .transactions
                        .sort_by(|a, b| b.date.cmp(&a.date));
                } else if outgoing {
                    if self.server.wallet.incoming_loaded {
                        self.server.wallet.transactions.extend(txs);
                    } else {
                        self.server.wallet.transactions = txs;
                    }
                    self.server.wallet.outgoing_loaded = true;
                    self.server
                        .wallet
                        .transactions
                        .sort_by(|a, b| b.date.cmp(&a.date));
                } else {
                    if self.server.wallet.outgoing_loaded {
                        self.server.wallet.transactions.extend(txs);
                    } else {
                        self.server.wallet.transactions = txs;
                    }
                    self.server.wallet.incoming_loaded = true;
                    self.server
                        .wallet
                        .transactions
                        .sort_by(|a, b| b.date.cmp(&a.date));
                }
                if outgoing {
                    self.server.wallet.outgoing_next_offset = next;
                } else {
                    self.server.wallet.incoming_next_offset = next;
                }
                self.project_wallet();
                true
            }
            "tonNfts" if key == "wallet_nfts" => {
                let (nfts, next) = srv::parse_ton_nfts(update);
                self.server.wallet.nfts = nfts;
                self.server.wallet.nfts_next_offset = next;
                self.project_wallet();
                true
            }
            "starTransactions" if key.starts_with("stars_txs_") => {
                let Some(generation) = key
                    .rsplit(':')
                    .next()
                    .and_then(|value| value.parse::<u64>().ok())
                else {
                    return true;
                };
                if generation != self.server.stars.generation {
                    return true;
                }
                let (balance, mut txs, next) = srv::parse_star_transactions(update);
                let outgoing = key.contains("_out");
                let more = key.contains("_more_");
                if outgoing {
                    for tx in &mut txs {
                        // 出账方向的金额和纳米星都要取负：只翻整数部分时，
                        // +0.85 这类纯小数交易会变成「-0」并被判成收入。
                        tx.amount = -tx.amount.abs();
                        tx.nanostar_amount = -tx.nanostar_amount.abs();
                    }
                }
                self.server.stars.balance = balance;
                if more {
                    self.server.stars.transactions.extend(txs);
                    self.server
                        .stars
                        .transactions
                        .sort_by(|a, b| b.date.cmp(&a.date));
                } else if outgoing {
                    if self.server.stars.incoming_loaded {
                        self.server.stars.transactions.extend(txs);
                    } else {
                        self.server.stars.transactions = txs;
                    }
                    self.server.stars.outgoing_loaded = true;
                    self.server
                        .stars
                        .transactions
                        .sort_by(|a, b| b.date.cmp(&a.date));
                } else {
                    if self.server.stars.outgoing_loaded {
                        self.server.stars.transactions.extend(txs);
                    } else {
                        self.server.stars.transactions = txs;
                    }
                    self.server.stars.incoming_loaded = true;
                    self.server
                        .stars
                        .transactions
                        .sort_by(|a, b| b.date.cmp(&a.date));
                }
                if outgoing {
                    self.server.stars.outgoing_next_offset = next;
                } else {
                    self.server.stars.incoming_next_offset = next;
                }
                self.project_stars();
                true
            }
            "starPaymentOptions" if key == "stars_options" => {
                self.server.stars.options = srv::parse_star_options(update);
                self.project_stars();
                true
            }
            "starRevenueStatistics" if key == "revenue" => {
                self.server.revenue = srv::parse_star_revenue(update);
                self.project_revenue();
                true
            }
            "tonTransactions" if key == "revenue_ton" => {
                let (_, txs, _) = srv::parse_ton_transactions(update);
                self.project_revenue();
                self.project_revenue_ton(&txs);
                true
            }
            "optionValueBoolean" | "optionValueInteger" | "optionValueString"
            | "optionValueEmpty" => {
                if let Some(name) = key.strip_prefix("option:") {
                    let value = srv::parse_option_value(update);
                    self.apply_option(&name.to_owned(), &value);
                }
                true
            }
            "tonWalletTransferResult" if key == "wallet_send" => {
                crate::ui::components::toast::success("转账已广播，等待确认");
                // 上一单的收款人解析结果必须清掉：下一单若还用用户名，必须重新解析。
                self.reset_wallet_recipient();
                self.refresh_settings_page(SettingsPage::Wallet);
                true
            }
            "paymentForm" if key == "stars_purchase_form" => {
                let Some(plan) = self.server.stars.pending_purchase.clone() else {
                    crate::ui::components::toast::error("充值请求已失效，请重试");
                    return true;
                };
                let form_id = update.get("id").and_then(srv::int_of).unwrap_or(0);
                let form_type = update
                    .pointer("/type/@type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if form_id == 0 || form_type != "paymentFormTypeStars" {
                    self.server.stars.pending_purchase = None;
                    crate::ui::components::toast::error("Telegram 未返回可用的 Stars 支付表单");
                    return true;
                }
                let invoice = td::InputInvoice::inputInvoiceTelegram {
                    purpose: td::TelegramPaymentPurpose::telegramPaymentPurposeStars {
                        currency: plan.currency,
                        amount: plan.amount,
                        star_count: plan.stars,
                        chat_id: 0,
                    },
                };
                self.settings_request(
                    "stars_purchase_send",
                    Priority::High,
                    td::send_payment_form(invoice, form_id, String::new(), String::new(), 0),
                );
                true
            }
            "paymentResult" if key == "stars_purchase_send" => {
                let success = update
                    .get("success")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let verification_url = update
                    .get("verification_url")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.server.stars.pending_purchase = None;
                if success {
                    crate::ui::components::toast::success("Stars 充值成功");
                    self.refresh_settings_page(SettingsPage::Stars);
                } else if !verification_url.is_empty() {
                    if let Err(error) = open_url(verification_url) {
                        crate::ui::components::toast::error(error);
                    }
                    crate::ui::components::toast::info("请在浏览器完成支付验证");
                } else {
                    crate::ui::components::toast::error("支付未完成");
                }
                true
            }
            "ok" if key == "stars_purchase_send" => {
                self.server.stars.pending_purchase = None;
                crate::ui::components::toast::success("Stars 充值成功");
                self.refresh_settings_page(SettingsPage::Stars);
                true
            }
            "httpUrl" if key == "stars_withdraw" => {
                let url = srv::parse_http_url(update);
                if !url.is_empty() {
                    if let Err(error) = open_url(&url) {
                        crate::ui::components::toast::error(error);
                    }
                }
                true
            }
            "seconds" if key == "act:ping_proxy" => {
                let seconds = srv::parse_seconds(update);
                crate::ui::components::toast::success(crate::i18n::tr_fmt(
                    "代理延迟 {} ms",
                    &[seconds.max(0).to_string()],
                ));
                true
            }
            "tonWalletSecretPhrase" if key == "wallet_secret" => {
                self.settings.wallet_extra.phrase_words = srv::parse_secret_phrase(update)
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect();
                self.settings.wallet_extra.phrase_step = 3;
                true
            }
            "ok" if key == "act:block" || key == "act:unblock" => {
                self.settings_request(
                    "blocked",
                    Priority::Normal,
                    td::get_blocked_message_senders(td::BlockList::blockListMain, 0, 100),
                );
                true
            }
            // 个人频道：只在「设了某个频道」时提示 EditProfileChannelSet，移除时不弹。
            "ok" if key == "act:personal_chat" => {
                if self.settings.account_extra.personal_chat_id != 0 {
                    crate::ui::components::toast::success(crate::i18n::tr(
                        "EditProfileChannelSet",
                        "个人主页频道已更新",
                    ));
                }
                true
            }
            "ok" if key == "act:clear_storage" => {
                self.server.loads.clear_key(page_key(SettingsPage::Storage));
                self.load_settings_storage();
                true
            }
            "ok" if key.starts_with("act:") => {
                self.complete_settings_action(key);
                true
            }
            "ok" if key.starts_with("wallet_") => true,
            "ok" if key.starts_with("proxy_")
                || key == "act:add_proxy"
                || key == "act:enable_proxy"
                || key == "act:disable_proxy"
                || key == "act:remove_proxy" =>
            {
                self.settings_request("proxies", Priority::Normal, td::get_proxies());
                true
            }
            // 用户名收款人解析第一步（searchPublicChat）：回包是 chat，对端 user id 在
            // type.chatTypePrivate.user_id 里；群 / 频道 / 机器人没有对端，直接判定为不能按用户名收款。
            "chat" if key == "ton_recipient" => {
                match srv::private_chat_user_id(update) {
                    Some(user_id) => {
                        self.settings.wallet_extra.send_resolved_user_id = user_id;
                        self.settings.wallet_extra.send_note =
                            Some("已找到该用户，正在查询其 TON 钱包地址…".to_owned());
                        // 第二步：拿钱包地址（TDLib 会把没有钱包的用户跳过）。
                        self.settings_request(
                            "ton_recipient_addr",
                            Priority::High,
                            td::get_user_ton_wallet_addresses(vec![user_id]),
                        );
                    }
                    // 用户名存在但不是个人账号：明确提示改用地址转账（V3 不留静默分支）。
                    None => self.fail_wallet_recipient(
                        "该用户名不是个人账号，无法按用户名收款，请改用 TON 地址转账",
                    ),
                }
                true
            }
            // 第二步（getUserTonWalletAddresses）：回包是 userTonWalletAddresses。
            // 没有地址 = 该用户还没有 TON 钱包，提示改用地址转账（V3：不静默）。
            "userTonWalletAddresses" if key == "ton_recipient_addr" => {
                match srv::first_ton_wallet_address(update) {
                    Some(wallet) => {
                        if wallet.user_id > 0 {
                            self.settings.wallet_extra.send_resolved_user_id = wallet.user_id;
                        }
                        self.settings.wallet_extra.send_resolved_address = wallet.address.clone();
                        self.settings.wallet_extra.send_resolving = false;
                        self.settings.wallet_extra.send_note = Some(format!(
                            "已解析到收款钱包 {}；点「发送」才会真正转账",
                            srv::short_ton_address(&wallet.address)
                        ));
                        crate::ui::components::toast::success("已解析到收款人钱包地址");
                        // 私密评论需要对方 public_key，TDLib 用「全 0」表示没有公钥：
                        // 当前只发公开评论，这里保留一行日志，便于后续接入私密评论。
                        eprintln!(
                            "[wallet] 收款人 user_id={} 公钥={}",
                            wallet.user_id,
                            if srv::public_key_present(&wallet.public_key) {
                                "有"
                            } else {
                                "无（只能发公开评论）"
                            }
                        );
                    }
                    None => {
                        self.fail_wallet_recipient("该用户还没有 TON 钱包地址，请改用 TON 地址转账")
                    }
                }
                true
            }
            _ if key == "raw" => {
                #[cfg(debug_assertions)]
                {
                    self.settings.net_extra.dev_tdlib_result = Some(
                        serde_json::to_string_pretty(update).unwrap_or_else(|_| update.to_string()),
                    );
                }
                crate::ui::components::toast::success(format!("TDLib 已返回 {kind}"));
                true
            }
            _ => false,
        };
        if handled {
            self.server.loads.note_response(key);
        }
        handled
    }

    /// 用 chat 缓存刷新候选频道与「个人频道」卡片（getChat / updateChatTitle / updateChatPhoto）。
    ///
    /// 三个来源各自只带部分字段，走 `apply_personal_chat_info` 只覆盖拿到的部分：
    /// 改标题不会把头像清掉，换头像也不会把标题清掉。
    pub(super) fn refresh_personal_chat_candidate(&mut self, chat_id: i64) {
        let Some(chat) = self.chats.get(chat_id).cloned() else {
            return;
        };
        let candidate = personal_chat_candidate_from_chat(chat_id, &chat);
        self.settings
            .account_extra
            .apply_personal_chat_info(&candidate);
        // 订阅者数量只在 chat_full_info 上：候选行还没拿到时补一次（每个候选只发一次）。
        let in_candidates = self
            .settings
            .account_extra
            .personal_chat_candidates
            .iter()
            .any(|row| row.chat_id == chat_id);
        let has_subscribers = self
            .settings
            .account_extra
            .personal_chat_candidates
            .iter()
            .any(|row| row.chat_id == chat_id && row.subscribers.is_some());
        if in_candidates && !has_subscribers {
            if let Some(supergroup_id) = chat.supergroup_id {
                self.settings_request(
                    &format!("personal_chat_subs:{chat_id}"),
                    Priority::Low,
                    td::get_supergroup_full_info(supergroup_id),
                );
            }
        }
    }

    fn complete_settings_action(&mut self, key: &str) {
        let Some(page) = settings_page_for_key(key) else {
            return;
        };
        if matches!(key, "act:business_bot" | "act:business_bot_delete") {
            self.server.profile.business_bot_loaded = false;
            self.server.profile.business_bot_user_id = 0;
            self.server.profile.business_bot = None;
        }
        match page {
            SettingsPage::EditProfile => self.load_settings_profile(),
            SettingsPage::Privacy => self.load_settings_privacy(),
            SettingsPage::Notifications => self.load_settings_notifications(),
            SettingsPage::Devices => self.load_settings_sessions(),
            SettingsPage::Folders => self.load_settings_folders(),
            SettingsPage::Storage => self.load_settings_storage(),
            SettingsPage::Proxy => self.load_settings_proxies(),
            SettingsPage::Wallet => self.load_settings_wallet(),
            SettingsPage::Stars => self.load_settings_stars(),
            SettingsPage::GramRevenue => self.load_settings_revenue(),
            SettingsPage::Advanced => self.load_settings_advanced(),
            _ => {}
        }
        if !matches!(
            key,
            "act:name" | "act:bio" | "act:username" | "act:username_toggle" | "act:personal_chat"
        ) {
            crate::ui::components::toast::success("设置已同步");
        }
    }

    pub(crate) fn handle_settings_error(&mut self, extra: &str, message: &str, code: i64) {
        let Some(key) = extra.strip_prefix("settings:") else {
            return;
        };
        // 两步验证的认证门禁失败：错误留在弹窗里
        // 不要套「设置操作失败」的通用 toast，也不要清已验证密码之外的界面状态。
        if key == "act:password_check" {
            self.settings.security_extra.two_step_verified.clear();
            self.settings.security_extra.two_step_error =
                crate::i18n::tr("CheckPasswordWrong", "您输入的密码不正确。");
            crate::ui::components::toast::error(
                self.settings.security_extra.two_step_error.clone(),
            );
            let _ = message;
            return;
        }
        if message.contains("WALLET_UNAVAILABLE") {
            self.server.wallet.unavailable = true;
        }
        // 转账 / 收款人解析失败：先按错误分类决定弹窗去留（V3 的反馈那一档），
        // 再继续走下面的通用流程（日志 + toast），避免同一件事弹两条提示。
        if matches!(key, "wallet_send" | "ton_recipient" | "ton_recipient_addr") {
            self.handle_wallet_failure(message);
            eprintln!("[settings] 请求失败 key={key} code={code}: {message}");
            return;
        }
        if key.starts_with("stars_purchase_") {
            self.server.stars.pending_purchase = None;
        }
        let is_action = is_settings_action_key(key);
        if let Some(page) = settings_page_for_key(key) {
            let page_key = page_key(page);
            if is_action {
                self.server.loads.clear_key(page_key);
                self.load_settings_page(page);
            } else {
                let retry_at = if (400..500).contains(&code) {
                    self.clock + 300.0
                } else {
                    self.clock + 15.0
                };
                self.server
                    .loads
                    .fail_request(key, message.to_owned(), retry_at);
            }
        }
        if key == "personal_chats" {
            // 拉候选失败：别把弹窗永远卡在「正在加载」。
            self.settings.account_extra.personal_chats_loading = false;
        }
        if key == "business_bot" && code == 404 {
            // 未绑定业务机器人是正常状态，不是错误：标记已加载，避免每次 userFullInfo
            // 回包都重发（那条请求只会再 404 一次）。
            self.server.profile.business_bot_loaded = true;
            self.server.profile.business_bot_user_id = 0;
            self.server.profile.business_bot = None;
            self.project_profile();
        }
        #[cfg(debug_assertions)]
        if key == "raw" {
            self.settings.net_extra.dev_tdlib_result = Some(format!("ERROR: {message}"));
        }
        // 失败必须留日志：toast 只给用户看，key / code 才是定位请求的依据
        //（曾出现「加载设置失败：Not Found」，但日志里查不到是哪条请求）。
        eprintln!("[settings] 请求失败 key={key} code={code}: {message}");
        if settings_failure_is_empty_state(code, is_action) {
            // 404 = TDLib 明确回答「这条数据不存在」（未绑定业务机器人、候选频道已失效、
            // 号码格式化信息拿不到…），对**页面加载**来说是正常空态，页面已有兜底内容。
            // 「加载设置失败：Not Found」，看起来像坏了。
            return;
        }
        let text = if is_action {
            crate::i18n::tr_named("设置操作失败：{message}", &[("message", &message)])
        } else {
            crate::i18n::tr_named("加载设置失败：{message}", &[("message", &message)])
        };
        crate::ui::components::toast::error(text);
    }

    /// 启动期版本绑定：TDLib 运行时版本应与编译期 schema 一致。
    pub(super) fn note_tdlib_version(&self, version: &str) {
        if version.is_empty() {
            return;
        }
        let expected = env!("TD_SCHEMA_VERSION");
        if version == expected {
            return;
        }
        static REPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if REPORTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        eprintln!("[tdlib] 版本不一致：运行 {version}，schema {expected}");
        crate::ui::components::toast::error(format!(
            "TDLib 版本不一致：运行 {version} / 编译 {expected}，界面可能异常"
        ));
    }

    fn apply_option(&mut self, name: &str, value: &str) {
        self.server
            .options
            .insert(name.to_owned(), value.to_owned());
        match name {
            "can_ignore_sensitive_content_restrictions" => {
                self.settings.security_extra.sensitive_available = value == "true";
            }
            "ignore_sensitive_content_restrictions" => {
                self.settings.security_extra.ignore_sensitive = value == "true";
                self.server.privacy.ignore_sensitive = value == "true";
            }
            "notification_group_count_max" => {
                self.server.notifications.group_count_max = value.parse().unwrap_or_default();
            }
            "notification_group_size_max" => {
                self.server.notifications.group_size_max = value.parse().unwrap_or_default();
            }
            "enabled_proxy_id" => {
                self.server.proxies.enabled_id = value.parse().unwrap_or(0);
                self.project_proxies();
            }
            "million_gram_to_usd_rate" => {
                let rate = value.parse::<f64>().unwrap_or(0.0) / 1_000_000.0;
                self.server.revenue.usd_rate = rate;
                self.settings.wallet_extra.revenue_usd_rate = rate as f32;
            }
            "star_withdrawal_count_min" => {
                self.server.stars.withdrawal_min = value.parse().unwrap_or(0);
            }
            "star_withdrawal_count_max" => {
                self.server.stars.withdrawal_max = value.parse().unwrap_or(0);
            }
            "version" => {
                self.tdlib_version = value.to_owned();
            }
            _ => {}
        }
        self.project_options();
        if name == "version" {
            self.note_tdlib_version(value);
        }
    }

    /// settings 相关 update / 响应按字符串键分发（JSON 是唯一实现）。
    pub(super) fn handle_settings_update(&mut self, kind: &str, update: &Value) -> bool {
        match kind {
            "updateUserFullInfo" => {
                if update.get("user_id").and_then(Value::as_i64) == self.self_user_id {
                    if let Some(full) = update.get("user_full_info") {
                        self.server.profile.apply_full(full);
                        self.project_profile();
                    }
                }
                true
            }
            "updateUserPrivacySettingRules" => {
                let setting = update
                    .get("setting")
                    .and_then(|v| v.get("@type"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let setting = PRIVACY_SETTINGS
                    .iter()
                    .copied()
                    .chain([PRIVACY_PHONE_FIND, PRIVACY_P2P_CALLS])
                    .find(|candidate| *candidate == setting);
                if let (Some(setting), Some(rules)) = (setting, update.get("rules")) {
                    self.server
                        .privacy
                        .rules
                        .insert(setting, PrivacyRules::from_json(rules));
                    self.project_privacy();
                }
                false
            }
            "updateScopeNotificationSettings" => {
                let scope = update
                    .get("scope")
                    .and_then(|v| v.get("@type"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let index = match scope {
                    "notificationSettingsScopePrivateChats" => 0,
                    "notificationSettingsScopeGroupChats" => 1,
                    "notificationSettingsScopeChannelChats" => 2,
                    _ => return false,
                };
                if let Some(settings) = update.get("notification_settings") {
                    self.server.notifications.scopes[index] =
                        srv::ScopeNotification::from_json(settings);
                    self.project_notifications();
                }
                false
            }
            "updateChatFolders" => {
                let invite_links = std::mem::take(&mut self.server.folders.invite_links);
                self.server.folders = srv::parse_chat_folders(update);
                self.server.folders.invite_links = invite_links;
                let ids: Vec<i32> = self.server.folders.folders.iter().map(|f| f.id).collect();
                for id in ids {
                    if !self.server.folders.details.contains_key(&id) {
                        self.settings_request(
                            &format!("folder:{id}"),
                            Priority::Normal,
                            td::get_chat_folder(id),
                        );
                    }
                }
                self.project_folders();
                false
            }
            "updateOption" => {
                if let Some(name) = update.get("name").and_then(Value::as_str) {
                    let value = update
                        .get("value")
                        .map(srv::parse_option_value)
                        .unwrap_or_default();
                    self.apply_option(&name.to_owned(), &value);
                }
                false
            }
            "updateTonWalletState" => {
                if let Some(state) = update.get("state") {
                    self.server.wallet.state = srv::WalletState::from_json(state);
                    self.project_wallet();
                }
                false
            }
            "updateTonWalletGaslessTransfersInfo" => {
                if let Some(info) = update.get("info") {
                    self.server.wallet.gasless_left = srv::int_field(info, "left_count") as i32;
                    self.server.wallet.gasless_reset_date =
                        srv::int_field(info, "reset_date") as i32;
                    self.project_wallet();
                }
                false
            }
            "updateOwnedStarCount" => {
                self.server.stars.balance = update
                    .pointer("/star_amount/star_count")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                self.project_stars();
                false
            }
            "updateStarRevenueStatus" => {
                if let Some(status) = update.get("status") {
                    self.server.revenue.total_stars = status
                        .pointer("/total_amount/star_count")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    self.server.revenue.current_stars = status
                        .pointer("/current_amount/star_count")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    self.server.revenue.available_stars = status
                        .pointer("/available_amount/star_count")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    self.server.revenue.withdrawal_enabled =
                        srv::bool_field(status, "withdrawal_enabled");
                    self.project_revenue();
                }
                false
            }
            _ => false,
        }
    }

    fn business_minute_text(minute: i32) -> String {
        let minute = minute.clamp(0, 24 * 60);
        format!("{:02}:{:02}", minute / 60, minute % 60)
    }

    fn project_business_hours(
        extra: &mut crate::settings::account::AccountExtra,
        timezone: &str,
        intervals: &[(i32, i32)],
    ) {
        extra.hours_enabled = !intervals.is_empty();
        extra.hours_timezone = if timezone.is_empty() {
            "UTC".to_owned()
        } else {
            timezone.to_owned()
        };
        extra.hours_days_enabled = vec![false; 7];
        extra.hours_start = vec!["09:00".to_owned(); 7];
        extra.hours_end = vec!["18:00".to_owned(); 7];
        let mut starts: [Option<i32>; 7] = [None; 7];
        let mut ends: [Option<i32>; 7] = [None; 7];
        for &(start, end) in intervals {
            let start = start.clamp(0, 7 * 24 * 60);
            let end = end.clamp(start + 1, 8 * 24 * 60);
            let mut cursor = start;
            while cursor < end {
                let absolute_day = cursor / (24 * 60);
                let day = (absolute_day % 7) as usize;
                let day_start = absolute_day * 24 * 60;
                let local_start = cursor - day_start;
                let local_end = (end.min(day_start + 24 * 60) - day_start).max(local_start + 1);
                starts[day] = Some(
                    starts[day]
                        .map(|value| value.min(local_start))
                        .unwrap_or(local_start),
                );
                ends[day] = Some(
                    ends[day]
                        .map(|value| value.max(local_end))
                        .unwrap_or(local_end),
                );
                extra.hours_days_enabled[day] = true;
                cursor += local_end - local_start;
            }
        }
        for day in 0..7 {
            if let (Some(start), Some(end)) = (starts[day], ends[day]) {
                extra.hours_start[day] = Self::business_minute_text(start);
                extra.hours_end[day] = Self::business_minute_text(end);
            }
        }
    }

    pub(super) fn project_profile(&mut self) {
        // 只读投影：`server` 与 `settings` 是两个字段，拆开借用就够了，不整份克隆（H11）。
        let profile = &self.server.profile;
        let p = profile;
        if !p.loaded {
            return;
        }
        self.settings.profile.first_name = p.first_name.clone();
        self.settings.profile.last_name = p.last_name.clone();
        self.settings.profile.username = p.username.clone();
        self.settings.profile.phone = p.phone.clone();
        self.settings.profile.bio = p.bio.clone();
        // 编辑资料表单草稿：用户名在 user 回包里，简介在 userFullInfo 回包里，两份数据
        // 先后到达，各自到达时都试着回填一次（回填过的草稿不再被增量推送覆盖，
        // 见 AccountExtra::hydrate_draft）。草稿必须在资料回包到达后回填，
        // 否则个人介绍会一直显示为空。
        let mut draft = self
            .settings
            .account_extra
            .draft
            .clone()
            .unwrap_or_default();
        if p.full_loaded {
            draft.bio = p.bio.clone();
        }
        draft.first_name = p.first_name.clone();
        draft.last_name = p.last_name.clone();
        draft.username = p.username.clone();
        self.settings.account_extra.hydrate_draft(draft);
        if let Some(birthday) = p.birthday {
            self.settings.account_extra.birthday = birthday.to_text();
            self.settings.account_extra.birthday_hide_year = birthday.year == 0;
        }
        self.settings.account_extra.extra_usernames = p.active_usernames.clone();
        self.settings.account_extra.disabled_usernames = p.disabled_usernames.clone();
        // 手机号展示：服务端格式化结果优先，没拿到时界面回落原始号码（先显示原值，
        // 格式化结果随后替换）。
        self.settings.account_extra.phone_display = p
            .phone_info
            .as_ref()
            .map(|info| info.display())
            .unwrap_or_default();
        self.settings.account_extra.phone_is_anonymous = p
            .phone_info
            .as_ref()
            .map(|info| info.is_anonymous)
            .unwrap_or(false);
        // 个人主页频道：只认服务端 id（0 = 未设置），标题 / 头像从 chat 缓存补。
        self.settings
            .account_extra
            .sync_personal_chat_id(p.personal_chat_id);
        if p.personal_chat_id != 0 {
            if let Some(chat) = self.chats.get(p.personal_chat_id) {
                let candidate = personal_chat_candidate_from_chat(p.personal_chat_id, chat);
                self.settings
                    .account_extra
                    .apply_personal_chat_info(&candidate);
            } else {
                self.queue.push(
                    format!("getChat:{}", p.personal_chat_id),
                    Priority::Low,
                    td::get_chat(p.personal_chat_id),
                );
            }
        }
        if p.full_loaded {
            Self::project_business_hours(
                &mut self.settings.account_extra,
                &p.business_hours_timezone,
                &p.business_hours,
            );
            self.settings.account_extra.business_address = p.business_address.clone();
        }
        // 尾部还要动 `self`（发请求 / 写 profile）：先把要用的标量抄出来，借用到此结束。
        let display_name = p.display_name();
        let username = p.username.clone();
        let user_id = p.user_id;
        if p.business_bot_loaded {
            let bot_id = p.business_bot_user_id;
            let username = self
                .users
                .get(&bot_id)
                .and_then(|user| user.username.clone());
            self.settings.account_extra.chatbot_username = username.unwrap_or_default();
            // 先把 id 拷出来再发请求：`p` 借的是 `self.server.profile`，
            // 跨字段拆 borrow 比整份 clone 便宜（H11）。
            if bot_id != 0 && self.users.get(&bot_id).is_none() {
                self.settings_request("business_bot_user", Priority::Low, td::get_user(bot_id));
            }
        }
        // 自己的头像底色以「设置 → 编辑资料 → 头像底色」为准；用户没改过时
        // 跟随 TDLib 下发的资料强调色，不再按 user_id 取模。
        if !self.settings.account_extra.avatar_accent_customized {
            if let Some(user) = self.users.get(&user_id) {
                self.settings.account_extra.avatar_accent = user.accent as usize;
            }
        }
        self.profile = (
            display_name,
            username,
            self.settings.account_extra.avatar_accent as u8,
        );
        if let Some(photo) = self.users.get(&user_id).and_then(|user| user.photo.clone()) {
            self.self_photo = Some(photo);
        }
    }

    pub(super) fn project_privacy(&mut self) {
        let privacy = &self.server.privacy;
        for (index, setting) in PRIVACY_SETTINGS.iter().enumerate() {
            let visibility = privacy
                .rules(*setting)
                .map(PrivacyRules::visibility)
                .unwrap_or(Visibility::Everyone);
            match index {
                0 => self.settings.privacy.phone_visibility = visibility,
                1 => self.settings.privacy.last_seen = visibility,
                2 => self.settings.privacy.profile_photo = visibility,
                3 => self.settings.security_extra.bio = visibility,
                4 => self.settings.security_extra.birthdate = visibility,
                5 => self.settings.security_extra.audio = visibility,
                6 => self.settings.privacy.forward = visibility,
                7 => self.settings.security_extra.calls = visibility,
                8 => self.settings.security_extra.gifts = visibility,
                9 => self.settings.security_extra.voice = visibility,
                10 => self.settings.security_extra.new_chat = visibility,
                11 => self.settings.privacy.group_invite = visibility,
                _ => {}
            }
        }
        if let Some(rules) = privacy.rules(PRIVACY_PHONE_FIND) {
            self.settings.security_extra.phone_find = rules.visibility();
        }
        self.settings.security_extra.privacy_exceptions = (0..PRIVACY_SETTINGS.len())
            .map(|index| {
                let rules = privacy.rules(PRIVACY_SETTINGS[index]);
                let always_ids = rules.map(|rules| rules.allowed_users()).unwrap_or_default();
                let never_ids = rules
                    .map(|rules| rules.restricted_users())
                    .unwrap_or_default();
                crate::settings::security::PrivacyExceptions {
                    always: always_ids
                        .iter()
                        .map(|id| {
                            self.sender_name(*id, false)
                                .unwrap_or_else(|| id.to_string())
                        })
                        .collect(),
                    never: never_ids
                        .iter()
                        .map(|id| {
                            self.sender_name(*id, false)
                                .unwrap_or_else(|| id.to_string())
                        })
                        .collect(),
                    always_ids,
                    never_ids,
                    always_input: String::new(),
                    never_input: String::new(),
                }
            })
            .collect();
        self.settings.privacy.blocked_total = privacy.blocked_total;
        // 封禁名单同样要真实头像与用户自己的颜色：按 is_chat 从会话 / 用户缓存取。
        let users = &self.users;
        let chats = &self.chats;
        let blocked: Vec<BlockedUser> = privacy
            .blocked
            .iter()
            .map(|sender| {
                let (photo, accent) = if sender.is_chat {
                    chats
                        .get(sender.id)
                        .map(|chat| (chat.photo.clone(), chat.accent))
                        .unwrap_or_default()
                } else {
                    users
                        .get(&sender.id)
                        .map(|user| (user.photo.clone(), user.accent))
                        .unwrap_or_default()
                };
                BlockedUser {
                    id: sender.id,
                    is_chat: sender.is_chat,
                    name: if sender.name.is_empty() {
                        if sender.is_chat {
                            crate::i18n::tr_named("频道 {id}", &[("id", &sender.id.to_string())])
                        } else {
                            crate::i18n::tr_named("用户 {id}", &[("id", &sender.id.to_string())])
                        }
                    } else {
                        sender.name.clone()
                    },
                    username: sender.username.clone(),
                    photo,
                    accent,
                }
            })
            .collect();
        self.settings.privacy.blocked_users = blocked;
        self.settings.privacy.two_step = privacy.password.has_password;
        let mut unknown: Vec<i64> = Vec::new();
        for exception in &self.settings.security_extra.privacy_exceptions {
            for id in exception
                .always_ids
                .iter()
                .chain(exception.never_ids.iter())
            {
                if self.sender_name(*id, false).is_none() && !unknown.contains(id) {
                    unknown.push(*id);
                }
            }
        }
        // 尾部三个字段先抄成本地值，借用到此结束，后面的财务 / 请求不会再撞借用。
        let ttl_days = privacy.account_ttl_days;
        let auto_delete = privacy.auto_delete_seconds;
        let show_read_date = privacy.show_read_date;
        for id in unknown {
            self.request_sender(id, false);
        }
        if let Some(days) = ttl_days {
            self.settings.security_extra.account_ttl_days = days;
        }
        if let Some(seconds) = auto_delete {
            self.settings.privacy.auto_delete = auto_delete_from_seconds(seconds);
        }
        if let Some(show) = show_read_date {
            self.settings.security_extra.hide_read_time = !show;
        }
    }

    fn sender_name(&self, id: i64, is_chat: bool) -> Option<String> {
        if is_chat {
            self.chats.get(id).map(|chat| chat.title.clone())
        } else {
            self.users.get(&id).map(|user| user.display())
        }
    }

    fn request_sender(&mut self, id: i64, is_chat: bool) {
        if is_chat {
            self.queue
                .push(format!("getChat:{id}"), Priority::Low, td::get_chat(id));
        } else {
            self.queue
                .push(format!("getUser:{id}"), Priority::Low, td::get_user(id));
        }
    }

    pub(super) fn project_sessions(&mut self) {
        // 只读投影：server 与 settings 是不同字段，直接借，不整份克隆（H11）。
        let sessions = &self.server.sessions;
        self.settings.devices = sessions.sessions.iter().map(srv::device_to_view).collect();
        if sessions.inactive_ttl_days > 0 {
            self.settings.storage_extra.device_ttl_index = match sessions.inactive_ttl_days {
                0..=7 => 0,
                8..=30 => 1,
                31..=90 => 2,
                91..=180 => 3,
                _ => 3,
            };
        }
    }

    pub(super) fn project_folders(&mut self) {
        let folders = &self.server.folders;
        self.settings.folders = folders.folders.clone();
        self.settings.storage_extra.folder_mock_chats = self
            .chats
            .sorted()
            .into_iter()
            .take(200)
            .map(|chat| crate::settings::storage::MockChat {
                id: chat.id,
                title: chat.title.clone(),
                accent: chat.accent,
                photo: chat.photo.clone(),
            })
            .collect();
        self.settings.storage_extra.folder_tags_enabled = folders.tags_enabled;
        self.settings.storage_extra.folder_links = folders
            .folders
            .iter()
            .map(|folder| {
                folders
                    .invite_links
                    .get(&folder.id)
                    .cloned()
                    .unwrap_or_default()
            })
            .collect();
        if let Some(index) = self.settings.storage_extra.folder_editing {
            if let Some(links) = self.settings.storage_extra.folder_links.get(index) {
                self.settings.storage_extra.folder_draft.share_links = links.clone();
            }
        }
        self.main_list_position = folders.main_position;
        self.chat_folders = folders
            .folders
            .iter()
            .map(|folder| crate::store::models::TdFolder {
                id: folder.id,
                name: folder.name.clone(),
                icon_name: folder.icon_name.clone(),
            })
            .collect();
        self.rebuild_folder_tabs();
    }

    pub(super) fn project_proxies(&mut self) {
        let proxies = &self.server.proxies;
        self.settings.proxy.proxies = proxies
            .list
            .iter()
            .map(|proxy| crate::settings::ProxyEntry {
                name: if proxy.comment.is_empty() {
                    proxy.kind_label().to_owned()
                } else {
                    proxy.comment.clone()
                },
                kind: proxy.kind_label().to_owned(),
                addr: proxy.address(),
            })
            .collect();
        self.settings.net_extra.proxies = proxies
            .list
            .iter()
            .map(|proxy| crate::settings::net::ProxyRow {
                id: proxy.id,
                server: proxy.server.clone(),
                kind: proxy.kind,
                port: proxy.port.to_string(),
                path: proxy.path.clone(),
                secret: proxy.secret.clone(),
                username: proxy.username.clone(),
                password: proxy.password.clone(),
                comment: proxy.comment.clone(),
                enabled: proxy.enabled || proxy.id == proxies.enabled_id,
            })
            .collect();
        self.settings.net_extra.proxy_mode = self.settings.proxy.mode_index();
        self.settings.proxy.enabled = proxies.enabled_id > 0;
    }

    pub(super) fn project_wallet(&mut self) {
        let wallet = &self.server.wallet;
        if wallet.state.loaded {
            self.settings.wallet.gram_balance = wallet.state.balance_text();
            self.settings.wallet_extra.ton_address = wallet.state.address.clone();
            self.settings.wallet_extra.backup_enabled = wallet.state.is_backup_enabled;
            self.settings.wallet_extra.gasless_left = wallet.gasless_left.max(0) as u32;
        }
        self.settings.wallet_extra.wallet_txs_loaded = true;
        // 交易对方如果是用户，头像 / 底色从 users 缓存补（列表里不再只有首字母）。
        let mut txs: Vec<crate::settings::Transaction> = wallet
            .transactions
            .iter()
            .map(srv::wallet_tx_to_view)
            .collect();
        for tx in &mut txs {
            if tx.peer_user_id > 0 {
                if let Some(user) = self.users.get(&tx.peer_user_id) {
                    tx.peer_title = user.display();
                    tx.peer_deleted = user.deleted;
                    tx.photo = user.photo.clone();
                    tx.accent = Some(user.accent);
                }
            }
        }
        self.settings.wallet.wallet_transactions = txs;
        self.settings.wallet.wallet_has_more =
            !wallet.incoming_next_offset.is_empty() || !wallet.outgoing_next_offset.is_empty();
        self.settings.wallet_extra.collectibles = wallet
            .nfts
            .iter()
            .map(|nft| crate::settings::wallet::Collectible {
                name: nft.name.clone(),
                subtitle: if nft.collection.is_empty() {
                    nft.index.clone()
                } else {
                    nft.collection.clone()
                },
            })
            .collect();
    }

    pub(super) fn project_stars(&mut self) {
        let stars = &self.server.stars;
        self.settings.wallet.stars_balance = stars.balance.max(0).min(u32::MAX as i64) as u32;
        // 先把快照投影成纯文本视图，再单独补对方资料（users / chats 缓存）：
        // `starTransaction` 只带对方 id，名字与头像都在那两个缓存里。
        let mut views: Vec<crate::settings::Transaction> = stars
            .transactions
            .iter()
            .map(srv::star_tx_to_view)
            .collect();
        let mut missing_peers: Vec<i64> = Vec::new();
        for tx in &mut views {
            if tx.peer_user_id != 0 {
                if let Some(user) = self.users.get(&tx.peer_user_id) {
                    // 已注销账户：名字用「已注销账户」，头像走灰底（与资料页同一口径）。
                    tx.peer_title = user.display();
                    tx.peer_deleted = user.deleted;
                    tx.photo = user.photo.clone();
                    tx.accent = Some(user.accent);
                } else {
                    missing_peers.push(tx.peer_user_id);
                }
            } else if tx.peer_chat_id != 0 {
                if let Some(chat) = self.chats.get(tx.peer_chat_id) {
                    tx.peer_title = chat.title.clone();
                    tx.peer_deleted = chat.deleted;
                    tx.photo = chat.photo.clone();
                    tx.accent = Some(chat.accent);
                }
            }
        }
        // 礼物贴纸要落盘才画得出：和资料页礼物走同一条下载队列（TGS + 缩略图）。
        let mut gift_files: Vec<i32> = Vec::new();
        for view in &views {
            if let Some(gift) = &view.gift {
                if gift.file_id > 0 {
                    gift_files.push(gift.file_id);
                }
                if let Some(thumb) = &gift.thumbnail {
                    if thumb.file_id > 0 {
                        gift_files.push(thumb.file_id);
                    }
                }
            }
        }
        self.settings.wallet.star_transactions = views;
        self.settings.wallet.stars_has_more =
            !stars.incoming_next_offset.is_empty() || !stars.outgoing_next_offset.is_empty();
        self.settings.wallet_extra.stars_plans = stars
            .options
            .iter()
            .map(|plan| crate::settings::wallet::StarPlan {
                stars: plan.stars.max(0).min(u32::MAX as i64) as u32,
                price: plan.price_text(),
                additional: plan.is_additional,
                currency: plan.currency.clone(),
                amount: plan.amount,
            })
            .collect();
        self.settings.wallet_extra.stars_plans_loaded = true;
        self.settings.wallet_extra.stars_withdraw_min = stars.withdrawal_min.max(0) as u32;
        self.settings.wallet_extra.stars_withdraw_max = stars.withdrawal_max.max(0) as u32;
        self.settings.wallet_extra.stars_updated = String::new();
        // 对方资料还没到的（列表先占位）补一次 getUser；回包走 updateUser → 再投影。
        for id in missing_peers {
            self.request_user(id, "stars_tx");
        }
        if !gift_files.is_empty() {
            self.ensure_gift_downloads(gift_files);
        }
    }

    /// 示例数据构建：Stars 流水夹具（列表行与交易详情弹窗的截图用）。
    ///
    /// 只在 `--features demo` 编译；真实数据由 `project_stars` 从 TDLib 投影，
    /// 发布二进制里没有这些虚构交易（AGENTS §4）。
    #[cfg(feature = "demo")]
    pub(crate) fn seed_demo_stars(&mut self) {
        use crate::settings::{Transaction, TxPlatform};

        fn row(
            id: &str,
            amount: &str,
            positive: bool,
            kind: &str,
            peer: &str,
            peer_id: i64,
            date: &str,
            platform: Option<TxPlatform>,
            full_price: &str,
            count: i32,
            commission: i32,
            refund: bool,
        ) -> Transaction {
            Transaction {
                title: String::new(),
                subtitle: String::from(date),
                amount: String::from(amount),
                positive,
                platform,
                peer_user_id: peer_id,
                peer_chat_id: 0,
                peer_title: String::from(peer),
                peer_deleted: false,
                photo: None,
                accent: Some(2),
                tx_id: String::from(id),
                star_kind: String::from(kind),
                date_text: String::from(date),
                refund,
                star_count: count,
                commission_per_mille: commission,
                full_price: String::from(full_price),
                gift: None,
            }
        }

        self.settings.wallet.stars_balance = 128;
        self.settings.wallet.star_transactions = vec![
            row(
                "demo-star-1",
                "+13",
                true,
                "starTransactionTypeGiftSale",
                "xiaoqvan",
                900_001,
                "10月20日 23:26",
                None,
                "",
                0,
                0,
                false,
            ),
            row(
                "demo-star-2",
                "+50",
                true,
                "starTransactionTypeUserDeposit",
                "Zhong yang",
                900_002,
                "11月1日 16:12",
                None,
                "",
                0,
                0,
                false,
            ),
            row(
                "demo-star-3",
                "-50",
                false,
                "starTransactionTypeGiftPurchase",
                "枫叶",
                900_003,
                "7月17日 07:10",
                None,
                "",
                0,
                0,
                false,
            ),
            row(
                "demo-star-4",
                "+0.85",
                true,
                "starTransactionTypePaidMessageReceive",
                "团妃 @TuanFei",
                900_004,
                "9月3日 00:13",
                None,
                "1",
                1,
                150,
                false,
            ),
            row(
                "demo-star-5",
                "+100",
                true,
                "starTransactionTypeGooglePlayDeposit",
                "",
                0,
                "2月12日 03:05",
                Some(TxPlatform::GooglePlay),
                "",
                0,
                0,
                false,
            ),
            row(
                "demo-star-6",
                "-0.15",
                false,
                "starTransactionTypePaidMessageSend",
                "Powłaya molly",
                900_005,
                "8月2日 13:37",
                None,
                "",
                1,
                150,
                true,
            ),
        ];
        self.settings.wallet_extra.stars_updated = String::from("刚刚");
    }

    pub(super) fn project_revenue(&mut self) {
        let revenue = &self.server.revenue;
        self.settings.wallet.gram_revenue =
            srv::format_gram((revenue.available_gram.max(0) as f64) / 1_000_000_000.0);
        self.settings.wallet_extra.revenue_enabled = revenue.withdrawal_enabled;
        self.settings.wallet_extra.revenue_total =
            srv::format_gram((revenue.total_gram.max(0) as f64) / 1_000_000_000.0);
        self.settings.wallet_extra.revenue_usd_rate = revenue.usd_rate as f32;
    }

    fn project_revenue_ton(&mut self, txs: &[srv::WalletTransactionInfo]) {
        self.settings.wallet_extra.revenue_txs = txs.iter().map(srv::wallet_tx_to_view).collect();
    }

    pub(super) fn project_storage(&mut self) {
        if self.server.storage.fast.loaded {
            self.settings.storage_extra.storage_path =
                crate::tdlib::default_data_dir().display().to_string();
        }
        if self.server.storage.auto_download_loaded {
            let preset = &self.server.storage.auto_download[2];
            self.settings.storage_extra.auto_enabled = preset.enabled;
            self.settings.storage_extra.auto_photo_max_mb =
                (preset.max_photo_size.max(0) as u64 / 1024 / 1024).min(u32::MAX as u64) as u32;
            self.settings.storage_extra.auto_video_max_mb =
                (preset.max_video_size.max(0) as u64 / 1024 / 1024).min(u32::MAX as u64) as u32;
            self.settings.storage_extra.auto_file_max_mb =
                (preset.max_other_size.max(0) as u64 / 1024 / 1024).min(u32::MAX as u64) as u32;
        }
        let stats = &self.server.storage.stats;
        if !stats.loaded {
            return;
        }
        let mut totals: Vec<(String, i64, i32)> = Vec::new();
        for chat in &stats.by_chat {
            for row in &chat.by_type {
                if let Some(entry) = totals
                    .iter_mut()
                    .find(|(file_type, _, _)| *file_type == row.file_type)
                {
                    entry.1 += row.size;
                    entry.2 += row.count;
                } else {
                    totals.push((row.file_type.clone(), row.size, row.count));
                }
            }
        }
        totals.sort_by(|a, b| b.1.cmp(&a.1));
        let mut rows = Vec::new();
        for (index, (file_type, size, count)) in totals.iter().enumerate() {
            rows.push(crate::settings::storage::StorageTypeRow {
                file_type: file_type.clone(),
                label: storage_type_label(file_type).to_owned(),
                size_mb: bytes_to_mb(*size),
                count: (*count).max(0) as u32,
                color: index % 8,
                other: index >= 4,
            });
        }
        self.settings.storage_extra.storage_types = rows;

        let mut chats: Vec<crate::settings::storage::ChatUsage> = stats
            .by_chat
            .iter()
            .filter(|chat| chat.chat_id != 0 && chat.size > 0)
            .map(|chat| {
                let item = self.chats.get(chat.chat_id);
                let title = item
                    .map(|item| item.title.clone())
                    .unwrap_or_else(|| format!("会话 {}", chat.chat_id));
                let accent = item.map(|item| item.accent).unwrap_or_default();
                let photo = item.and_then(|item| item.photo.clone());
                let mut parts: Vec<crate::settings::storage::StoragePart> = chat
                    .by_type
                    .iter()
                    .filter(|row| row.size > 0)
                    .map(|row| crate::settings::storage::StoragePart {
                        file_type: row.file_type.clone(),
                        label: storage_type_label(&row.file_type).to_owned(),
                        size_mb: bytes_to_mb(row.size),
                        color: storage_type_color(&row.file_type),
                    })
                    .collect();
                parts.sort_by(|a, b| b.size_mb.cmp(&a.size_mb));
                crate::settings::storage::ChatUsage {
                    chat_id: chat.chat_id,
                    title,
                    accent,
                    photo,
                    size_mb: bytes_to_mb(chat.size),
                    count: chat.count.max(0) as u32,
                    parts,
                }
            })
            .collect();
        chats.sort_by(|a, b| b.size_mb.cmp(&a.size_mb));
        chats.truncate(50);
        self.settings.storage_extra.storage_chats = chats;
    }

    pub(crate) fn clear_storage(&mut self, file_types: &[String], chat_id: Option<i64>) {
        let types: Vec<td::FileType> = file_types
            .iter()
            .filter_map(|kind| file_type_from_name(kind))
            .collect();
        if types.is_empty() {
            return;
        }
        let chat_ids = chat_id.map(|id| vec![id]).unwrap_or_default();
        self.settings_request(
            "act:clear_storage",
            Priority::High,
            td::optimize_storage(
                i64::MAX,
                0,
                i32::MAX,
                0,
                types,
                chat_ids,
                Vec::new(),
                false,
                25,
            ),
        );
    }

    pub(super) fn project_notifications(&mut self) {
        let notifications = &self.server.notifications;
        if let Some(scope) = notifications.scopes.first() {
            self.settings.notifications.preview = scope.show_preview;
        }
    }

    pub(super) fn project_options(&mut self) {
        let mut options: Vec<(String, String)> = self
            .server
            .options
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        options.sort_by(|a, b| a.0.cmp(&b.0));
        #[cfg(debug_assertions)]
        {
            self.settings.net_extra.dev_options = options;
        }
    }

    fn request_folder_count(&mut self, id: i32) {
        if let Some(detail) = self.server.folders.details.get(&id).cloned() {
            self.settings_request(
                &format!("folder_count:{id}"),
                Priority::Low,
                td::get_chat_folder_chat_count(folder_to_chat_folder(&detail)),
            );
        }
    }
}

/// `ChatItem` → 候选频道展示数据（标题 / 头像 / 头像底色）。
///
/// 客户端缓存里的 chat 已经带好这三样（`chat_from_json` 解析 `title` / `photo` /
/// `profile_accent_color_id`），不需要再发请求。
fn personal_chat_candidate_from_chat(
    chat_id: i64,
    chat: &crate::store::models::ChatItem,
) -> crate::settings::account::PersonalChatCandidate {
    crate::settings::account::PersonalChatCandidate {
        chat_id,
        title: chat.title.clone(),
        photo: chat.photo.clone(),
        accent: chat.accent,
        // 订阅数不在 chat 上，随后由 getSupergroupFullInfo 单独补（见 refresh_personal_chat_candidate）。
        subscribers: None,
    }
}

fn is_settings_action_key(key: &str) -> bool {
    key.starts_with("act:")
        || key.starts_with("set_privacy:")
        || key.starts_with("privacy_search:")
        || key.starts_with("folder_link_create:")
        || key.starts_with("stars_purchase_")
        || matches!(
            key,
            "wallet_send"
                | "wallet_secret"
                | "stars_withdraw"
                | "raw"
                // 收款人解析两条请求都由用户点击触发：队列繁忙时必须走错误分支，
                // 不能被当成「页面加载失败」悄悄吞掉。
                | "ton_recipient"
                | "ton_recipient_addr"
        )
}

fn settings_page_for_key(key: &str) -> Option<SettingsPage> {
    if matches!(
        key,
        "me" | "full"
            | "phone_info"
            | "personal_chats"
            | "act:name"
            | "act:bio"
            | "act:username"
            | "act:username_toggle"
            | "act:birthday"
            | "act:avatar"
            | "act:avatar_delete"
            | "act:personal_chat"
            | "business_bot"
            | "business_bot_user"
            | "act:business_hours"
            | "act:business_location"
            | "act:business_bot_search"
            | "act:business_bot"
            | "act:business_bot_delete"
    ) {
        return Some(SettingsPage::EditProfile);
    }
    if key.starts_with("privacy:")
        || key.starts_with("privacy_search:")
        || key.starts_with("set_privacy:")
        || matches!(
            key,
            "blocked"
                | "password"
                | "ttl"
                | "auto_delete"
                | "read_date"
                | "act:password"
                | "act:password_check"
                | "act:sensitive"
                | "act:ttl"
                | "act:auto_delete"
                | "act:read_date"
                | "act:phone_find"
                | "act:block"
                | "act:unblock"
                | "act:block_search"
        )
    {
        return Some(SettingsPage::Privacy);
    }
    if key.starts_with("scope:") || key.starts_with("act:scope:") {
        return Some(SettingsPage::Notifications);
    }
    if matches!(
        key,
        "sessions" | "act:terminate" | "act:terminate_others" | "act:session_ttl"
    ) {
        return Some(SettingsPage::Devices);
    }
    if key.starts_with("folder:")
        || key.starts_with("folder_count:")
        || key.starts_with("folder_links:")
        || key.starts_with("folder_link_create:")
        || key.starts_with("act:folder_")
    {
        return Some(SettingsPage::Folders);
    }
    if matches!(
        key,
        "storage_fast" | "storage" | "network" | "auto_download" | "act:clear_storage"
    ) || key.starts_with("act:auto_download:")
    {
        return Some(SettingsPage::Storage);
    }
    if matches!(
        key,
        "proxies"
            | "act:ping_proxy"
            | "act:add_proxy"
            | "act:enable_proxy"
            | "act:disable_proxy"
            | "act:remove_proxy"
    ) {
        return Some(SettingsPage::Proxy);
    }
    if key.starts_with("wallet_") {
        return Some(SettingsPage::Wallet);
    }
    if key.starts_with("stars_") {
        return Some(SettingsPage::Stars);
    }
    if matches!(key, "revenue" | "revenue_ton" | "revenue_me") {
        return Some(SettingsPage::GramRevenue);
    }
    if key == "advanced_network" || key == "raw" {
        return Some(SettingsPage::Advanced);
    }
    if let Some(option) = key.strip_prefix("option:") {
        return Some(match option {
            "can_ignore_sensitive_content_restrictions"
            | "ignore_sensitive_content_restrictions"
            | "can_set_new_chat_privacy_settings" => SettingsPage::Privacy,
            "notification_group_count_max" | "notification_group_size_max" => {
                SettingsPage::Notifications
            }
            "enabled_proxy_id" => SettingsPage::Proxy,
            "can_use_ton_wallet" => SettingsPage::Wallet,
            "million_gram_to_usd_rate"
            | "star_withdrawal_count_min"
            | "star_withdrawal_count_max"
            | "star_top_up_disabled" => SettingsPage::Stars,
            _ => SettingsPage::Advanced,
        });
    }
    None
}

/// `getBusinessConnectedBot` 回包 → 已绑定 bot 的 user id（未绑定返回 0）。
///
/// TDLib 的实际回包类型是 `businessConnectedBotInfo`，bot 在 `bot` 子对象里
///（td_api.tl: `businessConnectedBotInfo bot:businessConnectedBot …`）；
/// 兼容旧封装里扁平 `bot_user_id` 的形态。
fn business_bot_user_id_from_json(update: &Value) -> i64 {
    update
        .get("bot")
        .and_then(|bot| bot.get("bot_user_id"))
        .or_else(|| update.get("bot_user_id"))
        .and_then(srv::int_of)
        .unwrap_or(0)
}

/// settings 请求失败是否属于「正常空态」。
///
/// TDLib 的 404 表示**这条数据不存在**（未绑定业务机器人、候选频道已失效、
/// 号码格式化信息拿不到等），对页面加载来说页面本身有兜底内容，不该弹
/// 「加载设置失败」。只有用户主动触发的动作（`act:` 等）仍必须报错。
fn settings_failure_is_empty_state(code: i64, is_action: bool) -> bool {
    !is_action && code == 404
}

#[cfg(test)]
mod settings_tdlib_tests {
    use super::*;

    #[test]
    fn business_hours_split_cross_midnight_and_cross_week() {
        let mut extra = crate::settings::account::AccountExtra::default();
        App::project_business_hours(&mut extra, "Asia/Shanghai", &[(22 * 60, 26 * 60)]);
        assert!(extra.hours_days_enabled[0]);
        assert!(extra.hours_days_enabled[1]);
        assert_eq!(extra.hours_start[0], "22:00");
        assert_eq!(extra.hours_end[0], "24:00");
        assert_eq!(extra.hours_start[1], "00:00");
        assert_eq!(extra.hours_end[1], "02:00");

        let mut sunday = crate::settings::account::AccountExtra::default();
        App::project_business_hours(&mut sunday, "UTC", &[(7 * 24 * 60 - 60, 7 * 24 * 60 + 60)]);
        assert!(sunday.hours_days_enabled[6]);
        assert!(sunday.hours_days_enabled[0]);
        assert_eq!(sunday.hours_start[6], "23:00");
        assert_eq!(sunday.hours_end[6], "24:00");
        assert_eq!(sunday.hours_start[0], "00:00");
        assert_eq!(sunday.hours_end[0], "01:00");
    }

    #[test]
    fn settings_keys_map_to_the_correct_page() {
        assert_eq!(
            settings_page_for_key("full"),
            Some(SettingsPage::EditProfile)
        );
        assert_eq!(
            settings_page_for_key("read_date"),
            Some(SettingsPage::Privacy)
        );
        assert_eq!(
            settings_page_for_key("act:auto_download:wifi"),
            Some(SettingsPage::Storage)
        );
        assert_eq!(
            settings_page_for_key("wallet_txs_more_out"),
            Some(SettingsPage::Wallet)
        );
        assert_eq!(
            settings_page_for_key("stars_txs_more_in"),
            Some(SettingsPage::Stars)
        );
        assert_eq!(
            settings_page_for_key("business_bot"),
            Some(SettingsPage::EditProfile)
        );
    }

    #[test]
    fn settings_404_on_load_is_empty_state() {
        // 加载类请求回 404 表示「这条数据不存在」：页面有兜底内容，不该弹
        //「加载设置失败」（用户看到的「加载设置失败：Not Found」就是这里来的）。
        assert!(settings_failure_is_empty_state(404, false));
        // 其它错误码仍然按失败处理。
        assert!(!settings_failure_is_empty_state(400, false));
        assert!(!settings_failure_is_empty_state(500, false));
        // 用户主动触发的动作不吞错（AGENTS 交互红线：动作必须有可见结果）。
        assert!(!settings_failure_is_empty_state(404, true));
    }

    #[test]
    fn business_connected_bot_info_uses_nested_bot_id() {
        // TDLib 实际回包：businessConnectedBotInfo，bot 在子对象里。
        let info = serde_json::json!({
            "@type": "businessConnectedBotInfo",
            "bot": { "@type": "businessConnectedBot", "bot_user_id": 5895998976i64 },
            "connection_date": 1_700_000_000,
            "device_model": "Desktop",
            "location": ""
        });
        assert_eq!(business_bot_user_id_from_json(&info), 5895998976);
        // 旧封装里的扁平形态仍然兼容。
        let flat = serde_json::json!({ "bot_user_id": 7i64 });
        assert_eq!(business_bot_user_id_from_json(&flat), 7);
        // 没绑定时返回 0（界面按「未绑定」画）。
        assert_eq!(business_bot_user_id_from_json(&serde_json::json!({})), 0);
    }

    // ── 钱包：用户名收款人两步解析（searchPublicChat → getUserTonWalletAddresses）──

    fn wallet_app() -> App {
        let mut app = App::new_headless();
        app.mock = false;
        // 打开转账弹窗并切到用户名模式，模拟用户点「解析收款人」之后的状态。
        app.settings.wallet_extra.send_open = true;
        app.settings.wallet_extra.send_mode = 0;
        app.settings.wallet_extra.send_username = "durov".to_owned();
        app
    }

    /// 第一步回包 `chat`：取到 user id 之后必须立刻发第二步请求。
    #[test]
    fn username_resolve_asks_for_wallet_address_after_chat_reply() {
        let mut app = wallet_app();
        app.handle_update(json!({
            "@type": "chat",
            "@extra": "settings:ton_recipient",
            "id": 42,
            "type": { "@type": "chatTypePrivate", "user_id": 777i64 }
        }));
        assert_eq!(app.settings.wallet_extra.send_resolved_user_id, 777);
        assert!(
            app.queue.contains("settings:ton_recipient_addr"),
            "拿到 user id 后必须继续问钱包地址"
        );
    }

    /// 第二步回包：地址落到 wallet_extra，弹窗结束「解析中」，且不再显示失败原因。
    #[test]
    fn wallet_address_reply_fills_recipient_for_confirmation() {
        let mut app = wallet_app();
        app.settings.wallet_extra.send_resolving = true;
        app.handle_update(json!({
            "@type": "userTonWalletAddresses",
            "@extra": "settings:ton_recipient_addr",
            "addresses": [{
                "@type": "userTonWalletAddress",
                "user_id": 777i64,
                "wallet_address": "UQBvH6vZk1l9Kk2mNq7rRt3sXy4zAb5cD6eF7gH8iJ9k",
                "public_key": "00ff"
            }]
        }));
        assert_eq!(app.settings.wallet_extra.send_resolved_user_id, 777);
        assert!(!app.settings.wallet_extra.send_resolved_address.is_empty());
        assert!(!app.settings.wallet_extra.send_resolving);
        let note = app
            .settings
            .wallet_extra
            .send_note
            .clone()
            .unwrap_or_default();
        assert!(
            note.contains("已解析到收款钱包"),
            "弹窗要显示解析出的地址：{note}"
        );
    }

    /// 拒绝侧：用户没有 TON 钱包时必须给明确中文原因，不能留下一个能点的「发送」。
    #[test]
    fn wallet_address_reply_without_address_keeps_recipient_unresolved() {
        let mut app = wallet_app();
        app.settings.wallet_extra.send_resolving = true;
        app.handle_update(json!({
            "@type": "userTonWalletAddresses",
            "@extra": "settings:ton_recipient_addr",
            "addresses": []
        }));
        assert_eq!(app.settings.wallet_extra.send_resolved_user_id, 0);
        assert!(app.settings.wallet_extra.send_resolved_address.is_empty());
        assert!(!app.settings.wallet_extra.send_resolving);
        let note = app
            .settings
            .wallet_extra
            .send_note
            .clone()
            .unwrap_or_default();
        assert!(
            note.contains("没有 TON 钱包地址"),
            "要提示改用地址转账：{note}"
        );
    }

    /// 拒绝侧：用户名指向群 / 频道时不能当收款人，提示改用地址转账。
    #[test]
    fn group_chat_reply_is_not_a_username_recipient() {
        let mut app = wallet_app();
        app.settings.wallet_extra.send_resolving = true;
        app.handle_update(json!({
            "@type": "chat",
            "@extra": "settings:ton_recipient",
            "id": 9,
            "type": { "@type": "chatTypeBasicGroup", "basic_group_id": 3 }
        }));
        assert_eq!(app.settings.wallet_extra.send_resolved_user_id, 0);
        assert!(!app.settings.wallet_extra.send_resolving);
        let note = app
            .settings
            .wallet_extra
            .send_note
            .clone()
            .unwrap_or_default();
        assert!(note.contains("不是个人账号"), "要说明原因：{note}");
        assert!(
            !app.queue.contains("settings:ton_recipient_addr"),
            "不该继续查地址"
        );
    }

    /// 错误分支：解析失败要清在飞态并留原因（V3），且不能把弹窗关掉。
    #[test]
    fn resolve_error_clears_pending_state() {
        let mut app = wallet_app();
        app.settings.wallet_extra.send_resolving = true;
        app.handle_settings_error("settings:ton_recipient", "USERNAME_NOT_OCCUPIED", 400);
        assert!(!app.settings.wallet_extra.send_resolving);
        assert_eq!(app.settings.wallet_extra.send_resolved_user_id, 0);
        assert!(
            app.settings.wallet_extra.send_open,
            "解析失败要留在弹窗里可重试"
        );
        let note = app
            .settings
            .wallet_extra
            .send_note
            .clone()
            .unwrap_or_default();
        assert!(note.contains("收款人解析失败"), "要写明失败原因：{note}");
    }

    /// 转账失败：可重试类（COMMENT_UNAVAILABLE）留弹窗，其它错误关窗并清收款人缓存。
    #[test]
    fn transfer_error_keeps_dialog_only_for_retryable_codes() {
        let mut app = wallet_app();
        app.settings.wallet_extra.send_resolved_user_id = 777;
        app.settings.wallet_extra.send_resolved_address = "UQabc".to_owned();
        app.handle_settings_error("settings:wallet_send", "COMMENT_UNAVAILABLE", 400);
        assert!(app.settings.wallet_extra.send_open, "可重试错误要留弹窗");
        assert_eq!(app.settings.wallet_extra.send_resolved_address, "UQabc");

        let mut app = wallet_app();
        app.settings.wallet_extra.send_resolved_user_id = 777;
        app.settings.wallet_extra.send_resolved_address = "UQabc".to_owned();
        app.handle_settings_error("settings:wallet_send", "WALLET_BALANCE_EMPTY", 400);
        assert!(
            !app.settings.wallet_extra.send_open,
            "不可重试错误必须关窗防二次转账"
        );
        assert!(app.settings.wallet_extra.send_resolved_address.is_empty());
    }

    /// 发送请求本身：金额按 nanogram 原样进队列（不经过 f64），收款人 id/地址原样传递。
    #[test]
    fn transfer_request_uses_nanograms_from_confirmation() {
        let mut app = wallet_app();
        // 余额充足：校验是执行端第二道闸（V1），余额为 0 时会被拒绝。
        app.server.wallet.state.gram_amount = 10_000_000_000;
        app.send_wallet_transfer(777, "UQabc", 1_500_000_000, "hi");
        assert!(app.queue.contains("settings:wallet_send"));
    }

    /// 执行端再判一次（V1）：空地址 / 非正金额 / 超余额都不许进队列，并 toast 拒绝。
    #[test]
    fn transfer_rejects_unusable_arguments_before_queueing() {
        let mut app = wallet_app();
        app.server.wallet.state.gram_amount = 1_000_000_000;
        // 空地址
        app.send_wallet_transfer(777, "   ", 1, "hi");
        assert!(!app.queue.contains("settings:wallet_send"));
        // 非正金额
        app.send_wallet_transfer(777, "UQabc", 0, "hi");
        assert!(!app.queue.contains("settings:wallet_send"));
        // 超过余额
        app.send_wallet_transfer(777, "UQabc", 5_000_000_000, "hi");
        assert!(!app.queue.contains("settings:wallet_send"));
        assert!(
            app.settings.wallet_extra.send_note.is_some(),
            "拒绝时要在弹窗里写明原因（V3）"
        );
        // 余额充足才放行
        app.send_wallet_transfer(777, "UQabc", 500_000_000, "hi");
        assert!(app.queue.contains("settings:wallet_send"));
    }
}

fn page_key(page: SettingsPage) -> &'static str {
    match page {
        SettingsPage::EditProfile => "edit-profile",
        SettingsPage::Privacy => "privacy",
        SettingsPage::Notifications => "notifications",
        SettingsPage::Devices => "devices",
        SettingsPage::Folders | SettingsPage::FolderEdit => "folders",
        SettingsPage::Storage | SettingsPage::StorageDetail => "storage",
        SettingsPage::Proxy => "proxy",
        SettingsPage::Wallet => "wallet",
        SettingsPage::Stars => "stars",
        SettingsPage::GramRevenue => "revenue",
        #[cfg(debug_assertions)]
        SettingsPage::Advanced | SettingsPage::Developer => "advanced",
        #[cfg(not(debug_assertions))]
        SettingsPage::Advanced => "advanced",
        SettingsPage::Language => "language",
        SettingsPage::Ai
        | SettingsPage::AiConversations
        | SettingsPage::AiTools
        | SettingsPage::AiTakeover => "ai",
        _ => "misc",
    }
}

fn open_url(url: &str) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://"))
        || url.chars().any(char::is_control)
    {
        return Err("仅允许打开 http/https 链接".to_owned());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .creation_flags(0x08000000)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

fn bytes_to_mb(bytes: i64) -> u32 {
    if bytes <= 0 {
        return 0;
    }
    ((bytes + 1_048_575) / 1_048_576).min(u32::MAX as i64) as u32
}

fn storage_type_label(file_type: &str) -> &'static str {
    match file_type {
        "fileTypePhoto" => "图片",
        "fileTypeVideo" => "视频",
        "fileTypeAnimation" => "动图",
        "fileTypeDocument" => "文件",
        "fileTypeAudio" => "音乐",
        "fileTypeVoiceNote" => "语音",
        "fileTypeVideoNote" => "视频消息",
        "fileTypeSticker" => "贴纸",
        "fileTypeProfilePhoto" => "头像",
        "fileTypeWallpaper" => "壁纸",
        "fileTypePhotoStory" | "fileTypeVideoStory" => "动态",
        _ => "其他",
    }
}

fn storage_type_color(file_type: &str) -> usize {
    match file_type {
        "fileTypePhoto" => 0,
        "fileTypeVideo" => 1,
        "fileTypeAnimation" => 6,
        "fileTypeDocument" => 2,
        "fileTypeAudio" => 3,
        "fileTypeVoiceNote" => 4,
        "fileTypeVideoNote" => 5,
        "fileTypeSticker" => 7,
        "fileTypeProfilePhoto" => 1,
        "fileTypeWallpaper" => 2,
        "fileTypePhotoStory" | "fileTypeVideoStory" => 3,
        _ => 6,
    }
}

fn auto_delete_from_seconds(seconds: i32) -> AutoDelete {
    match seconds {
        0 => AutoDelete::Off,
        86_400 => AutoDelete::Day,
        604_800 => AutoDelete::Week,
        _ => AutoDelete::Month,
    }
}

/// `chatFolder` JSON → 分组列表项字段（JSON 是唯一实现）。
fn apply_folder_detail(folder: &mut FolderEntry, detail: &Value) {
    folder.name = detail
        .pointer("/name/text/text")
        .and_then(Value::as_str)
        .unwrap_or(&folder.name)
        .to_owned();
    folder.icon_name = detail
        .pointer("/icon/name")
        .and_then(Value::as_str)
        .unwrap_or(&folder.icon_name)
        .to_owned();
    folder.icon = srv::icon_index(&folder.icon_name);
    folder.color_id = srv::int_field(detail, "color_id") as i32;
    folder.is_shareable = srv::bool_field(detail, "is_shareable");
    folder.include_contacts = srv::bool_field(detail, "include_contacts");
    folder.include_non_contacts = srv::bool_field(detail, "include_non_contacts");
    folder.include_bots = srv::bool_field(detail, "include_bots");
    folder.include_groups = srv::bool_field(detail, "include_groups");
    folder.include_channels = srv::bool_field(detail, "include_channels");
    folder.exclude_muted = srv::bool_field(detail, "exclude_muted");
    folder.exclude_read = srv::bool_field(detail, "exclude_read");
    folder.exclude_archived = srv::bool_field(detail, "exclude_archived");
    folder.pinned_chat_ids = srv::i64_array(detail.get("pinned_chat_ids"));
    folder.included_chat_ids = srv::i64_array(detail.get("included_chat_ids"));
    folder.excluded_chat_ids = srv::i64_array(detail.get("excluded_chat_ids"));
}

/// `ChatFolderInfo.id`：按 JSON 字段取。
fn chat_folder_info_id(value: &Value) -> Option<i32> {
    value.get("id").and_then(Value::as_i64).map(|id| id as i32)
}

/// `chatFolder` JSON → 声明层 `ChatFolder`（出站请求体；入站不再做 typed 反序列化）。
///
/// 分组名 / 图标的嵌套结构手工取值；分组名实体（自定义 emoji）不随请求回传。
pub(super) fn folder_to_chat_folder(detail: &Value) -> td::ChatFolder {
    let name = detail
        .get("name")
        .and_then(chat_folder_name_from_json)
        .unwrap_or(td::ChatFolderName::chatFolderName {
            text: td::FormattedText::formattedText {
                text: String::new(),
                entities: Vec::new(),
            },
            animate_custom_emoji: false,
        });
    let icon = detail
        .get("icon")
        .and_then(chat_folder_icon_from_json)
        .unwrap_or(td::ChatFolderIcon::chatFolderIcon {
            name: "Custom".to_owned(),
        });
    td::ChatFolder::chatFolder {
        name,
        icon: Some(icon),
        color_id: detail.get("color_id").and_then(Value::as_i64).unwrap_or(-1) as i32,
        is_shareable: srv::bool_field(detail, "is_shareable"),
        pinned_chat_ids: srv::i64_array(detail.get("pinned_chat_ids")),
        included_chat_ids: srv::i64_array(detail.get("included_chat_ids")),
        excluded_chat_ids: srv::i64_array(detail.get("excluded_chat_ids")),
        exclude_muted: srv::bool_field(detail, "exclude_muted"),
        exclude_read: srv::bool_field(detail, "exclude_read"),
        exclude_archived: srv::bool_field(detail, "exclude_archived"),
        include_contacts: srv::bool_field(detail, "include_contacts"),
        include_non_contacts: srv::bool_field(detail, "include_non_contacts"),
        include_bots: srv::bool_field(detail, "include_bots"),
        include_groups: srv::bool_field(detail, "include_groups"),
        include_channels: srv::bool_field(detail, "include_channels"),
    }
}

/// `chatFolderName` JSON → 声明层名字（出站只回传纯文本，实体留空）。
fn chat_folder_name_from_json(value: &Value) -> Option<td::ChatFolderName> {
    if value.get("@type").and_then(Value::as_str) != Some("chatFolderName") {
        return None;
    }
    Some(td::ChatFolderName::chatFolderName {
        text: td::FormattedText::formattedText {
            text: value
                .pointer("/text/text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            entities: Vec::new(),
        },
        animate_custom_emoji: srv::bool_field(value, "animate_custom_emoji"),
    })
}

/// `chatFolderIcon` JSON → 声明层图标（null / 未知构造器返回 None）。
fn chat_folder_icon_from_json(value: &Value) -> Option<td::ChatFolderIcon> {
    if value.get("@type").and_then(Value::as_str) != Some("chatFolderIcon") {
        return None;
    }
    Some(td::ChatFolderIcon::chatFolderIcon {
        name: srv::str_field(value, "name"),
    })
}

impl App {
    pub(crate) fn handle_settings_command(&mut self, command: SettingsCommand) {
        if self.mock {
            return;
        }
        match command {
            SettingsCommand::AiTestProvider(name) => self.ai_test_provider(&name),
            SettingsCommand::AiSummarizeStyle(title) => self.ai_summarize_style(&title),
            SettingsCommand::AiCompressTakeover(title) => self.ai_compress_takeover(&title),
            SettingsCommand::AiSaveSearchKey(key) => self.ai_save_search_key(&key),
            SettingsCommand::AiMcpSyncSecrets => self.ai_sync_mcp_secrets(),
            SettingsCommand::AiTestMcp(name) => self.ai_test_mcp(&name),
            SettingsCommand::AiOpenSkillsDir => self.ai_open_skills_dir(),
            SettingsCommand::AiRefreshSkills => self.ai_refresh_settings_skills(true),
            SettingsCommand::AiPickSkillFiles => self.ai_pick_skill_files(),
            SettingsCommand::AiConversationSetActive { chat_id, id } => {
                self.ai.store.set_active(chat_id, &id);
                self.ai_refresh_settings_conversations();
            }
            SettingsCommand::AiConversationOpen { chat_id } => {
                self.route = super::Route::Chats;
                self.open_chat(chat_id);
            }
            SettingsCommand::AiConversationRename { chat_id, id, title } => {
                let _ = self.ai.store.rename(chat_id, &id, &title);
                self.ai_refresh_settings_conversations();
            }
            SettingsCommand::AiConversationDelete { chat_id, id } => {
                self.ai.store.delete(chat_id, &id);
                self.ai_refresh_settings_conversations();
            }
            SettingsCommand::SaveProfile {
                first,
                last,
                username,
                bio,
            } => self.save_profile(&first, &last, &username, &bio),
            SettingsCommand::SetUsername(username) => self.set_username(&username),
            SettingsCommand::ToggleUsername { username, active } => {
                self.toggle_username(&username, active)
            }
            SettingsCommand::ReorderUsernames(usernames) => self.settings_request(
                "act:reorder_usernames",
                Priority::High,
                td::reorder_active_usernames(usernames),
            ),
            SettingsCommand::SetPersonalChannelId(chat_id) => self.settings_request(
                "act:personal_chat",
                Priority::High,
                td::set_personal_chat(chat_id),
            ),
            SettingsCommand::SetBirthdate(text) => self.set_birthdate(&text),
            SettingsCommand::SetProfilePhoto(path) => self.set_profile_photo(&path),
            SettingsCommand::DeleteProfilePhoto(photo_id) => self.delete_profile_photo(photo_id),
            SettingsCommand::SetPrivacyVisibility { index, visibility } => {
                self.set_privacy_visibility(index, visibility)
            }
            SettingsCommand::AddPrivacyException {
                index,
                always,
                query,
            } => self.add_privacy_exception(index, always, &query),
            SettingsCommand::RemovePrivacyException {
                index,
                always,
                user_id,
            } => self.remove_privacy_exception(index, always, user_id),
            SettingsCommand::SetTwoStepPassword {
                old,
                new,
                hint,
                email,
                remove,
            } => self.set_two_step_password(&old, &new, &hint, &email, remove),
            SettingsCommand::VerifyTwoStepPassword { password } => {
                self.verify_two_step_password(&password)
            }
            SettingsCommand::SetRecoveryEmailAddress { password, email } => {
                self.set_recovery_email_address(&password, &email)
            }
            SettingsCommand::CheckRecoveryEmailAddressCode(code) => {
                self.check_recovery_email_address_code(&code)
            }
            SettingsCommand::SetIgnoreSensitive(enabled) => self.set_ignore_sensitive(enabled),
            SettingsCommand::SetAccountTtl(days) => self.set_account_ttl(days),
            SettingsCommand::SetDefaultAutoDelete(seconds) => self.set_default_auto_delete(seconds),
            SettingsCommand::SetPhoneFinding(visibility) => self.set_phone_finding(visibility),
            SettingsCommand::SetHideReadDate(hide) => self.set_hide_read_date(hide),
            SettingsCommand::SetBusinessHours {
                enabled,
                time_zone_id,
                intervals,
            } => self.set_business_hours(enabled, time_zone_id, intervals),
            SettingsCommand::SetBusinessLocation { address } => self.set_business_location(address),
            SettingsCommand::SetBusinessChatbot { username } => self.set_business_chatbot(username),
            SettingsCommand::SetAutoDownload {
                enabled: _,
                photo_mb,
                video_mb,
                file_mb,
            } => self.set_auto_download(photo_mb, video_mb, file_mb),
            SettingsCommand::SearchAndBlock(query) => self.search_and_block(&query),
            SettingsCommand::UnblockSender(sender) => self.unblock_sender(&sender),
            SettingsCommand::TerminateSession(session_id) => self.terminate_session(session_id),
            SettingsCommand::TerminateOtherSessions => self.terminate_other_sessions(),
            SettingsCommand::SetInactiveSessionTtl(days) => self.set_inactive_session_ttl(days),
            SettingsCommand::SetScopeNotification {
                index,
                mute_for,
                show_preview,
            } => {
                let mute_for = mute_for.unwrap_or_else(|| {
                    self.server
                        .notifications
                        .scopes
                        .get(index)
                        .map(|scope| scope.mute_for)
                        .unwrap_or(0)
                });
                self.set_scope_notification(index, mute_for, show_preview);
            }
            SettingsCommand::SaveFolder {
                index,
                name,
                included_chat_ids,
                excluded_chat_ids,
            } => self.save_folder_from_view(index, &name, included_chat_ids, excluded_chat_ids),
            SettingsCommand::DeleteFolder(id) => self.delete_folder(id),
            SettingsCommand::SetFolderTags(enabled) => self.set_folder_tags(enabled),
            SettingsCommand::RefreshFolderInviteLinks(folder_id) => {
                self.refresh_folder_invite_links(folder_id)
            }
            SettingsCommand::CreateFolderInviteLink {
                folder_id,
                name,
                chat_ids,
            } => self.create_folder_invite_link(folder_id, name, chat_ids),
            SettingsCommand::DeleteFolderInviteLink {
                folder_id,
                invite_link,
            } => self.delete_folder_invite_link(folder_id, invite_link),
            SettingsCommand::PurchaseStars {
                currency,
                amount,
                stars,
            } => self.purchase_stars(currency, amount, stars),
            SettingsCommand::ClearStorage {
                file_types,
                chat_id,
            } => self.clear_storage(&file_types, chat_id),
            SettingsCommand::RefreshProxies => self.refresh_proxies(),
            SettingsCommand::PingProxy(row) => self.ping_proxy(&row),
            SettingsCommand::AddProxy {
                server,
                port,
                kind,
                username,
                password,
                secret,
                path,
                comment,
                enable,
            } => self.add_proxy(
                &server, port, kind, &username, &password, &secret, &path, &comment, enable,
            ),
            SettingsCommand::EnableProxy(proxy_id) => self.enable_proxy(proxy_id),
            SettingsCommand::UseSystemProxy => self.use_system_proxy(),
            SettingsCommand::DisableProxy => self.disable_proxy(),
            SettingsCommand::RemoveProxy(proxy_id) => self.remove_proxy(proxy_id),
            SettingsCommand::RefreshPage(page) => self.refresh_settings_page(page),
            SettingsCommand::Wallpaper(command) => self.handle_wallpaper_command(command),
            SettingsCommand::LoadMoreWallet => self.load_more_wallet_transactions(),
            SettingsCommand::LoadMoreStars => self.load_more_star_transactions(),
            SettingsCommand::RequestWalletSecret(password) => self.request_wallet_secret(&password),
            SettingsCommand::ResolveWalletRecipient(username) => {
                self.begin_wallet_recipient_resolve(&username)
            }
            SettingsCommand::SendWalletTransfer {
                user_id,
                address,
                nanograms,
                comment,
            } => self.send_wallet_transfer(user_id, &address, nanograms, &comment),
            SettingsCommand::RequestStarWithdrawal { stars, password } => {
                self.request_star_withdrawal(stars, &password)
            }
            SettingsCommand::SendRaw(request) => {
                let Some(map) = request.as_object() else {
                    crate::ui::components::toast::error("TDLib 方法必须是 JSON 对象");
                    return;
                };
                if !map
                    .get("@type")
                    .and_then(Value::as_str)
                    .map(|name| !name.is_empty())
                    .unwrap_or(false)
                {
                    crate::ui::components::toast::error("TDLib 方法缺少 @type");
                    return;
                }
                let mut request = request;
                if let Some(map) = request.as_object_mut() {
                    map.remove("@extra");
                }
                if self
                    .queue
                    .push("settings:raw".to_owned(), Priority::High, request)
                {
                    crate::ui::components::toast::info("TDLib 方法已发送");
                } else {
                    crate::ui::components::toast::error("请求队列繁忙，请稍后重试");
                }
            }
            SettingsCommand::LogOut => {
                let id = self.active_account_id().to_owned();
                match self.logout_account(&id) {
                    Ok(()) => crate::ui::components::toast::success("已退出登录"),
                    Err(error) => crate::ui::components::toast::error(error),
                }
            }
        }
    }

    pub(crate) fn set_username(&mut self, username: &str) {
        self.settings_request(
            "act:username",
            Priority::High,
            td::set_username(username.trim().trim_start_matches('@').to_owned()),
        );
    }

    pub(crate) fn toggle_username(&mut self, username: &str, active: bool) {
        self.settings_request(
            "act:username_toggle",
            Priority::High,
            td::toggle_username_is_active(
                username.trim().trim_start_matches('@').to_owned(),
                active,
            ),
        );
    }

    pub(crate) fn set_birthdate(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            self.settings_request(
                "act:birthday",
                Priority::High,
                td::set_birthdate().birthdate(td::Birthdate::birthdate {
                    day: 0,
                    month: 0,
                    year: 0,
                }),
            );
            return;
        }
        let parts: Vec<&str> = text.split('-').collect();
        let (year, month, day) = if parts.len() == 3 {
            (
                parts[0].parse::<i32>().unwrap_or(0),
                parts[1].parse::<i32>().unwrap_or(0),
                parts[2].parse::<i32>().unwrap_or(0),
            )
        } else if parts.len() == 2 {
            (
                0,
                parts[0].parse::<i32>().unwrap_or(0),
                parts[1].parse::<i32>().unwrap_or(0),
            )
        } else {
            return;
        };
        if month <= 0 || day <= 0 {
            return;
        }
        let year = if self.settings.account_extra.birthday_hide_year {
            0
        } else {
            year
        };
        self.settings_request(
            "act:birthday",
            Priority::High,
            td::set_birthdate().birthdate(td::Birthdate::birthdate { day, month, year }),
        );
    }

    pub(crate) fn set_profile_photo(&mut self, path: &std::path::Path) {
        self.settings_request(
            "act:avatar",
            Priority::High,
            td::set_profile_photo(
                td::InputChatPhoto::inputChatPhotoStatic {
                    photo: td::InputFile::inputFileLocal {
                        path: path.display().to_string(),
                    },
                },
                true,
            ),
        );
    }

    pub(crate) fn delete_profile_photo(&mut self, photo_id: i64) {
        self.settings_request(
            "act:avatar_delete",
            Priority::High,
            td::delete_profile_photo(photo_id),
        );
    }

    pub(crate) fn save_profile(&mut self, first: &str, last: &str, username: &str, bio: &str) {
        self.settings_request(
            "act:name",
            Priority::High,
            td::set_name(first.to_owned(), last.to_owned()),
        );
        self.settings_request("act:bio", Priority::High, td::set_bio(bio.to_owned()));
        let username = username.trim().trim_start_matches('@');
        if username != self.server.profile.username {
            self.settings_request(
                "act:username",
                Priority::High,
                td::set_username(username.to_owned()),
            );
        }
    }

    pub(crate) fn add_privacy_exception(&mut self, index: usize, always: bool, query: &str) {
        let query = query.trim().trim_start_matches('@').to_owned();
        if query.is_empty() || index >= PRIVACY_SETTINGS.len() {
            return;
        }
        self.settings_request(
            &format!("privacy_search:{index}:{}", if always { 1 } else { 0 }),
            Priority::High,
            td::search_public_chat(query),
        );
    }

    pub(crate) fn remove_privacy_exception(&mut self, index: usize, always: bool, user_id: i64) {
        if index >= PRIVACY_SETTINGS.len() {
            return;
        }
        {
            let Some(exception) = self
                .settings
                .security_extra
                .privacy_exceptions
                .get_mut(index)
            else {
                return;
            };
            let ids = if always {
                &mut exception.always_ids
            } else {
                &mut exception.never_ids
            };
            let Some(position) = ids.iter().position(|id| *id == user_id) else {
                return;
            };
            ids.remove(position);
            let names = if always {
                &mut exception.always
            } else {
                &mut exception.never
            };
            if position < names.len() {
                names.remove(position);
            }
        }
        self.apply_privacy_exception(index);
    }

    fn apply_privacy_exception(&mut self, index: usize) {
        let Some(setting) = PRIVACY_SETTINGS.get(index).copied() else {
            return;
        };
        let visibility = self
            .server
            .privacy
            .rules(setting)
            .map(PrivacyRules::visibility)
            .unwrap_or(Visibility::Everyone);
        let (allow, deny) = self
            .settings
            .security_extra
            .privacy_exceptions
            .get(index)
            .map(|exception| (exception.always_ids.clone(), exception.never_ids.clone()))
            .unwrap_or_default();
        self.set_privacy_rule_set(setting, visibility, &allow, &deny);
    }

    pub(crate) fn set_privacy_visibility(&mut self, index: usize, visibility: Visibility) {
        let Some(setting) = PRIVACY_SETTINGS.get(index).copied() else {
            return;
        };
        let (allow, deny) = self
            .settings
            .security_extra
            .privacy_exceptions
            .get(index)
            .map(|exception| (exception.always_ids.clone(), exception.never_ids.clone()))
            .unwrap_or_default();
        self.set_privacy_rule_set(setting, visibility, &allow, &deny);
    }

    pub(crate) fn set_privacy_rule_set(
        &mut self,
        setting: &'static str,
        visibility: Visibility,
        allow_users: &[i64],
        deny_users: &[i64],
    ) {
        let rules = privacy_rules_with(visibility, allow_users, deny_users);
        self.settings_request(
            &format!("set_privacy:{setting}"),
            Priority::High,
            td::set_user_privacy_setting_rules(privacy_setting(setting), rules),
        );
    }

    pub(crate) fn set_business_hours(
        &mut self,
        enabled: bool,
        time_zone_id: String,
        intervals: Vec<(i32, i32)>,
    ) {
        if !enabled || intervals.is_empty() {
            self.settings_request(
                "act:business_hours",
                Priority::High,
                td::set_business_opening_hours(),
            );
            return;
        }
        let time_zone_id = time_zone_id.trim().to_owned();
        if time_zone_id.is_empty() || intervals.len() > 28 {
            crate::ui::components::toast::error("营业时间时区不能为空，且最多 28 个时间段");
            return;
        }
        let intervals = intervals
            .into_iter()
            .filter_map(|(start, end)| {
                let start = start.clamp(0, 7 * 24 * 60);
                let end = end.clamp(start + 1, 8 * 24 * 60);
                Some(
                    td::BusinessOpeningHoursInterval::businessOpeningHoursInterval {
                        start_minute: start,
                        end_minute: end,
                    },
                )
            })
            .collect();
        self.settings_request(
            "act:business_hours",
            Priority::High,
            td::set_business_opening_hours().opening_hours(
                td::BusinessOpeningHours::businessOpeningHours {
                    time_zone_id,
                    opening_hours: intervals,
                },
            ),
        );
    }

    pub(crate) fn set_business_location(&mut self, address: String) {
        let address = address.trim().to_owned();
        if address.is_empty() {
            self.settings_request(
                "act:business_location",
                Priority::High,
                td::set_business_location(),
            );
        } else if address.chars().count() > 96 {
            crate::ui::components::toast::error("Business 地址不能超过 96 个字符");
        } else {
            self.settings_request(
                "act:business_location",
                Priority::High,
                td::set_business_location().location(td::BusinessLocation::businessLocation {
                    location: None,
                    address,
                }),
            );
        }
    }

    pub(crate) fn set_business_chatbot(&mut self, username: String) {
        let username = username.trim().trim_start_matches('@').to_owned();
        if username.is_empty() {
            let bot_user_id = self.server.profile.business_bot_user_id;
            if bot_user_id == 0 {
                crate::ui::components::toast::info("当前没有已连接的 Business Bot");
            } else {
                self.settings_request(
                    "act:business_bot_delete",
                    Priority::High,
                    td::delete_business_connected_bot(bot_user_id),
                );
            }
            return;
        }
        self.settings_request(
            "act:business_bot_search",
            Priority::High,
            td::search_public_chat(username),
        );
    }

    fn set_business_bot_user(&mut self, bot_user_id: i64) {
        let (recipients, rights) = match &self.server.profile.business_bot {
            Some(td::BusinessConnectedBot::businessConnectedBot {
                recipients, rights, ..
            }) => (recipients.clone(), rights.clone()),
            _ => (
                td::BusinessRecipients::businessRecipients {
                    chat_ids: Vec::new(),
                    excluded_chat_ids: Vec::new(),
                    select_existing_chats: true,
                    select_new_chats: true,
                    select_contacts: true,
                    select_non_contacts: true,
                    exclude_selected: false,
                },
                td::BusinessBotRights::businessBotRights {
                    can_reply: true,
                    can_read_messages: true,
                    can_delete_sent_messages: false,
                    can_delete_all_messages: false,
                    can_edit_name: false,
                    can_edit_bio: false,
                    can_edit_profile_photo: false,
                    can_edit_username: false,
                    can_view_gifts_and_stars: false,
                    can_sell_gifts: false,
                    can_change_gift_settings: false,
                    can_transfer_and_upgrade_gifts: false,
                    can_transfer_stars: false,
                    can_manage_stories: false,
                },
            ),
        };
        self.settings_request(
            "act:business_bot",
            Priority::High,
            td::set_business_connected_bot(td::BusinessConnectedBot::businessConnectedBot {
                bot_user_id,
                recipients,
                rights,
            }),
        );
    }

    pub(crate) fn set_phone_finding(&mut self, visibility: Visibility) {
        self.set_privacy_rule_set(PRIVACY_PHONE_FIND, visibility, &[], &[]);
    }

    pub(crate) fn set_hide_read_date(&mut self, hide: bool) {
        self.settings_request(
            "act:read_date",
            Priority::High,
            td::set_read_date_privacy_settings(
                td::ReadDatePrivacySettings::readDatePrivacySettings {
                    show_read_date: !hide,
                },
            ),
        );
    }

    pub(crate) fn set_auto_download(&mut self, photo_mb: u32, video_mb: u32, file_mb: u32) {
        // 以「高」预设（索引 2）为模板：其它字段（预加载视频 / 下一首 / 动态、
        // 通话省流量、上传码率）沿用 TDLib 给的默认值，只改用户能改的三档上限。
        let mut settings = self.server.storage.auto_download[2].clone();
        // 总开关由「图片 / 视频 / 文件是否全部关闭」推导
        // 控制全部媒体的语义（TDLib 侧本来也只有 is_auto_download_enabled 一个位）。
        settings.enabled = self.settings.storage_extra.auto_enabled;
        settings.max_photo_size =
            (photo_mb.max(1) as i64 * 1024 * 1024).min(i32::MAX as i64) as i32;
        settings.max_video_size = (video_mb.max(1) as i64) * 1024 * 1024;
        settings.max_other_size = (file_mb.max(1) as i64) * 1024 * 1024;
        let payload = td::AutoDownloadSettings::autoDownloadSettings {
            is_auto_download_enabled: settings.enabled,
            max_photo_file_size: settings.max_photo_size,
            max_video_file_size: settings.max_video_size,
            max_other_file_size: settings.max_other_size,
            video_upload_bitrate: settings.video_upload_bitrate,
            preload_large_videos: settings.preload_large_videos,
            preload_next_audio: settings.preload_next_audio,
            preload_stories: settings.preload_stories,
            use_less_data_for_calls: settings.use_less_data_for_calls,
        };
        // 四个网络类型都写：TDLib 的自动下载策略按 currentNetworkType 生效，
        // 只写 wifi + other 会让「移动网络 / 漫游」两档保持旧值，
        // 用户切到手机流量后设置看起来「没生效」。
        for (key, network) in [
            ("act:auto_download:wifi", td::NetworkType::networkTypeWiFi),
            (
                "act:auto_download:mobile",
                td::NetworkType::networkTypeMobile,
            ),
            (
                "act:auto_download:roaming",
                td::NetworkType::networkTypeMobileRoaming,
            ),
            ("act:auto_download:other", td::NetworkType::networkTypeOther),
        ] {
            self.settings_request(
                key,
                Priority::High,
                td::set_auto_download_settings(payload.clone(), network),
            );
        }
    }

    pub(crate) fn set_two_step_password(
        &mut self,
        old: &str,
        new: &str,
        hint: &str,
        email: &str,
        remove: bool,
    ) {
        let set_email = !email.trim().is_empty() && !remove;
        self.settings_request(
            "act:password",
            Priority::High,
            td::set_password(
                old.to_owned(),
                if remove {
                    String::new()
                } else {
                    new.to_owned()
                },
                if remove {
                    String::new()
                } else {
                    hint.to_owned()
                },
                set_email,
                if set_email {
                    email.to_owned()
                } else {
                    String::new()
                },
            ),
        );
    }

    /// 两步验证的「认证门禁」：用 `getRecoveryEmailAddress(password)` 校验当前密码。
    ///
    /// 用这个请求做认证：密码错误时 TDLib 直接回
    /// error（由 [Self::handle_settings_error] 落到弹窗错误行）；成功回包带
    /// `password_state` 与 `recovery_email_address`，并记下已验证密码供 setPassword /
    /// setRecoveryEmailAddress 复用。
    pub(crate) fn verify_two_step_password(&mut self, password: &str) {
        self.settings.security_extra.two_step_verified.clear();
        self.settings_request(
            "act:password_check",
            Priority::High,
            td::get_recovery_email_address(password.to_string()),
        );
    }

    /// 只改恢复邮箱（两步验证的邮箱步）：TDLib `setRecoveryEmailAddress`。
    ///
    /// 成功时服务端回 `recoveryEmailAddressCodeInfo`（已下发验证码邮件），随后由调用方
    /// 进入「输入验证码」步；失败走 `handle_settings_error` 统一 toast。
    pub(crate) fn set_recovery_email_address(&mut self, password: &str, email: &str) {
        let email = email.trim().to_string();
        if email.is_empty() {
            crate::ui::components::toast::error("请输入恢复邮箱");
            return;
        }
        self.settings_request(
            "act:recovery_email",
            Priority::High,
            td::set_recovery_email_address(password.to_string(), email),
        );
    }

    /// 校验恢复邮箱验证码：TDLib `checkRecoveryEmailAddressCode`。
    /// 成功后写回恢复邮箱并提示。
    pub(crate) fn check_recovery_email_address_code(&mut self, code: &str) {
        let code = code.trim().to_string();
        if code.is_empty() {
            crate::ui::components::toast::error("请输入验证码");
            return;
        }
        self.settings_request(
            "act:recovery_email_code",
            Priority::High,
            td::check_recovery_email_address_code(code),
        );
    }

    pub(crate) fn set_ignore_sensitive(&mut self, enabled: bool) {
        self.settings_request(
            "act:sensitive",
            Priority::High,
            td::set_option("ignore_sensitive_content_restrictions".to_owned())
                .value(td::OptionValue::optionValueBoolean { value: enabled }),
        );
    }

    pub(crate) fn set_account_ttl(&mut self, days: u32) {
        self.settings_request(
            "act:ttl",
            Priority::High,
            td::set_account_ttl(td::AccountTtl::accountTtl { days: days as i32 }),
        );
    }

    pub(crate) fn set_default_auto_delete(&mut self, seconds: i32) {
        self.settings_request(
            "act:auto_delete",
            Priority::High,
            td::set_default_message_auto_delete_time(
                td::MessageAutoDeleteTime::messageAutoDeleteTime { time: seconds },
            ),
        );
    }

    pub(crate) fn search_and_block(&mut self, query: &str) {
        let query = query.trim().trim_start_matches('@').to_owned();
        if query.is_empty() {
            return;
        }
        self.settings_request(
            "act:block_search",
            Priority::High,
            td::search_public_chat(query),
        );
    }

    pub(crate) fn block_chat(&mut self, chat_id: i64) {
        self.settings_request(
            "act:block",
            Priority::High,
            td::set_message_sender_block_list(td::MessageSender::messageSenderChat { chat_id })
                .block_list(td::BlockList::blockListMain),
        );
    }

    pub(crate) fn block_sender(&mut self, user_id: i64) {
        self.settings_request(
            "act:block",
            Priority::High,
            td::set_message_sender_block_list(td::MessageSender::messageSenderUser { user_id })
                .block_list(td::BlockList::blockListMain),
        );
    }

    pub(crate) fn unblock_sender(&mut self, sender: &BlockedUser) {
        let sender_id = if sender.is_chat {
            td::MessageSender::messageSenderChat { chat_id: sender.id }
        } else {
            td::MessageSender::messageSenderUser { user_id: sender.id }
        };
        self.settings_request(
            "act:unblock",
            Priority::High,
            td::set_message_sender_block_list(sender_id),
        );
    }

    pub(crate) fn terminate_session(&mut self, session_id: i64) {
        self.settings_request(
            "act:terminate",
            Priority::High,
            td::terminate_session(session_id),
        );
    }

    pub(crate) fn terminate_other_sessions(&mut self) {
        self.settings_request(
            "act:terminate_others",
            Priority::High,
            td::terminate_all_other_sessions(),
        );
    }

    pub(crate) fn set_inactive_session_ttl(&mut self, days: i32) {
        self.settings_request(
            "act:session_ttl",
            Priority::High,
            td::set_inactive_session_ttl(days),
        );
    }

    pub(crate) fn set_scope_notification(
        &mut self,
        index: usize,
        mute_for: i32,
        show_preview: bool,
    ) {
        let scope = match index {
            0 => "notificationSettingsScopePrivateChats",
            1 => "notificationSettingsScopeGroupChats",
            _ => "notificationSettingsScopeChannelChats",
        };
        let existing = self
            .server
            .notifications
            .scopes
            .get(index)
            .cloned()
            .unwrap_or_default();
        self.settings_request(
            &format!("act:scope:{index}"),
            Priority::High,
            td::set_scope_notification_settings(
                notification_scope(scope),
                td::ScopeNotificationSettings::scopeNotificationSettings {
                    mute_for,
                    sound_id: existing.sound_id,
                    show_preview,
                    use_default_mute_stories: existing.use_default_mute_stories,
                    mute_stories: existing.mute_stories,
                    story_sound_id: existing.story_sound_id,
                    show_story_poster: existing.show_story_poster,
                    disable_pinned_message_notifications: existing
                        .disable_pinned_message_notifications,
                    disable_mention_notifications: existing.disable_mention_notifications,
                },
            ),
        );
    }

    pub(crate) fn save_folder_from_view(
        &mut self,
        index: Option<usize>,
        name: &str,
        included_chat_ids: Vec<i64>,
        excluded_chat_ids: Vec<i64>,
    ) {
        let (id, folder) = match index {
            Some(index) => match self.settings.folders.get(index) {
                Some(folder) => (Some(folder.id), folder.clone()),
                None => (None, FolderEntry::default()),
            },
            None => (None, FolderEntry::default()),
        };
        let draft = self.settings.storage_extra.folder_draft.clone();
        let icon = srv::folder_icon_name(draft.icon);
        let payload = td::ChatFolder::chatFolder {
            name: td::ChatFolderName::chatFolderName {
                text: td::FormattedText::formattedText {
                    text: name.to_owned(),
                    entities: Vec::new(),
                },
                animate_custom_emoji: false,
            },
            icon: Some(td::ChatFolderIcon::chatFolderIcon {
                name: icon.to_owned(),
            }),
            color_id: draft.color,
            is_shareable: draft.is_shareable,
            pinned_chat_ids: folder.pinned_chat_ids,
            included_chat_ids,
            excluded_chat_ids,
            exclude_muted: draft.exclude_muted,
            exclude_read: draft.exclude_read,
            exclude_archived: draft.exclude_archived,
            include_contacts: draft.include_contacts,
            include_non_contacts: draft.include_non_contacts,
            include_bots: draft.include_bots,
            include_groups: draft.include_groups,
            include_channels: draft.include_channels,
        };
        if let Some(id) = id.filter(|id| *id != 0) {
            self.settings_request(
                "act:folder_save",
                Priority::High,
                td::edit_chat_folder(id, payload),
            );
        } else {
            self.settings_request(
                "act:folder_save",
                Priority::High,
                td::create_chat_folder(payload),
            );
        }
    }

    pub(crate) fn delete_folder(&mut self, id: i32) {
        if id == 0 {
            return;
        }
        self.settings_request(
            "act:folder_delete",
            Priority::High,
            td::delete_chat_folder(id, Vec::new()),
        );
    }

    pub(crate) fn set_folder_tags(&mut self, enabled: bool) {
        self.settings_request(
            "act:folder_tags",
            Priority::High,
            td::toggle_chat_folder_tags(enabled),
        );
    }

    pub(crate) fn refresh_proxies(&mut self) {
        self.settings_request("proxies", Priority::High, td::get_proxies());
    }

    pub(crate) fn ping_proxy(&mut self, row: &crate::settings::net::ProxyRow) {
        if row.id == 0 || row.server.trim().is_empty() {
            return;
        }
        let proxy_type = match row.kind {
            0 => td::ProxyType::proxyTypeSocks5 {
                username: row.username.clone(),
                password: row.password.clone(),
            },
            1 => td::ProxyType::proxyTypeHttp {
                username: row.username.clone(),
                password: row.password.clone(),
                http_only: false,
            },
            2 => td::ProxyType::proxyTypeMtproto {
                secret: row.secret.clone(),
            },
            _ => td::ProxyType::proxyTypeWeb {
                path: row.path.clone(),
                secret: row.secret.clone(),
            },
        };
        let port = row.port.trim().parse::<i32>().unwrap_or(0);
        self.settings_request(
            "act:ping_proxy",
            Priority::Normal,
            td::ping_proxy().proxy(td::Proxy::proxy {
                server: row.server.clone(),
                port,
                r#type: proxy_type,
            }),
        );
    }

    pub(crate) fn add_proxy(
        &mut self,
        server: &str,
        port: i32,
        kind: usize,
        username: &str,
        password: &str,
        secret: &str,
        path: &str,
        comment: &str,
        enable: bool,
    ) {
        let proxy_type = match kind {
            0 => td::ProxyType::proxyTypeSocks5 {
                username: username.to_owned(),
                password: password.to_owned(),
            },
            1 => td::ProxyType::proxyTypeHttp {
                username: username.to_owned(),
                password: password.to_owned(),
                http_only: false,
            },
            2 => td::ProxyType::proxyTypeMtproto {
                secret: secret.to_owned(),
            },
            _ => td::ProxyType::proxyTypeWeb {
                path: path.to_owned(),
                secret: secret.to_owned(),
            },
        };
        self.settings_request(
            "act:add_proxy",
            Priority::High,
            td::add_proxy(
                td::Proxy::proxy {
                    server: server.to_owned(),
                    port,
                    r#type: proxy_type,
                },
                enable,
                comment.to_owned(),
            ),
        );
    }

    pub(crate) fn enable_proxy(&mut self, proxy_id: i32) {
        self.settings_request(
            "act:enable_proxy",
            Priority::High,
            td::enable_proxy(proxy_id),
        );
    }

    pub(crate) fn disable_proxy(&mut self) {
        self.settings_request("act:disable_proxy", Priority::High, td::disable_proxy());
    }

    pub(crate) fn use_system_proxy(&mut self) {
        #[cfg(feature = "demo")]
        if self.mock {
            crate::ui::components::toast::info("示例数据构建不会连接代理");
            return;
        }
        self.proxy_applied = true;
        let mode = match self.settings.proxy.mode_index() {
            0 | 1 => self.settings.proxy.mode,
            _ => 0,
        };
        let applied = self.apply_proxy_config(mode, 0, "", 0, "", "");
        self.settings.proxy.enabled = applied;
        if !applied {
            match mode {
                0 => crate::ui::components::toast::info("未检测到系统代理，已直连"),
                1 => crate::ui::components::toast::warning("未检测到系统代理，已直连"),
                _ => {}
            }
        }
    }

    pub(crate) fn remove_proxy(&mut self, proxy_id: i32) {
        self.settings_request(
            "act:remove_proxy",
            Priority::High,
            td::remove_proxy(proxy_id),
        );
    }

    pub(crate) fn refresh_settings_page(&mut self, page: SettingsPage) {
        self.server.loads.clear_key(page_key(page));
        self.settings_page = page;
        self.ensure_settings_page_data();
    }

    pub(crate) fn refresh_folder_invite_links(&mut self, folder_id: i32) {
        self.settings_request(
            &format!("folder_links:{folder_id}"),
            Priority::Normal,
            td::get_chat_folder_invite_links(folder_id),
        );
    }

    pub(crate) fn create_folder_invite_link(
        &mut self,
        folder_id: i32,
        name: String,
        chat_ids: Vec<i64>,
    ) {
        if name.chars().count() > 32 {
            crate::ui::components::toast::error("邀请链接名称不能超过 32 个字符");
            return;
        }
        self.settings_request(
            &format!("folder_link_create:{folder_id}"),
            Priority::High,
            td::create_chat_folder_invite_link(folder_id, name, chat_ids),
        );
    }

    pub(crate) fn delete_folder_invite_link(&mut self, folder_id: i32, invite_link: String) {
        self.settings_request(
            &format!("act:folder_link_delete:{folder_id}"),
            Priority::High,
            td::delete_chat_folder_invite_link(folder_id, invite_link),
        );
    }

    pub(crate) fn purchase_stars(&mut self, currency: String, amount: i64, stars: i64) {
        if amount <= 0 || stars <= 0 || currency.is_empty() {
            crate::ui::components::toast::error("充值档位无效");
            return;
        }
        let plan = srv::StarPlanInfo {
            stars,
            amount,
            currency: currency.clone(),
            is_additional: false,
        };
        self.server.stars.pending_purchase = Some(plan);
        let invoice = td::InputInvoice::inputInvoiceTelegram {
            purpose: td::TelegramPaymentPurpose::telegramPaymentPurposeStars {
                currency,
                amount,
                star_count: stars,
                chat_id: 0,
            },
        };
        self.settings_request(
            "stars_purchase_form",
            Priority::High,
            td::get_payment_form(invoice),
        );
    }

    pub(crate) fn request_star_withdrawal(&mut self, stars: i64, password: &str) {
        let me = self.self_user_id.unwrap_or(0);
        self.settings_request(
            "stars_withdraw",
            Priority::High,
            td::get_star_withdrawal_url(
                td::MessageSender::messageSenderUser { user_id: me },
                stars,
                password.to_owned(),
            ),
        );
    }

    pub(crate) fn load_more_wallet_transactions(&mut self) {
        let generation = self.server.wallet.generation;
        for (name, offset, direction) in [
            (
                "more_in",
                self.server.wallet.incoming_next_offset.clone(),
                td::TransactionDirection::transactionDirectionIncoming,
            ),
            (
                "more_out",
                self.server.wallet.outgoing_next_offset.clone(),
                td::TransactionDirection::transactionDirectionOutgoing,
            ),
        ] {
            if !offset.is_empty() {
                self.settings_request(
                    &format!("wallet_txs_{name}:{generation}"),
                    Priority::Normal,
                    td::get_ton_wallet_transactions(offset, 20).direction(direction),
                );
            }
        }
    }

    pub(crate) fn load_more_star_transactions(&mut self) {
        let me = self.self_user_id.unwrap_or(0);
        let generation = self.server.stars.generation;
        for (name, offset, direction) in [
            (
                "more_in",
                self.server.stars.incoming_next_offset.clone(),
                td::TransactionDirection::transactionDirectionIncoming,
            ),
            (
                "more_out",
                self.server.stars.outgoing_next_offset.clone(),
                td::TransactionDirection::transactionDirectionOutgoing,
            ),
        ] {
            if !offset.is_empty() {
                self.settings_request(
                    &format!("stars_txs_{name}:{generation}"),
                    Priority::Normal,
                    td::get_star_transactions(
                        td::MessageSender::messageSenderUser { user_id: me },
                        String::new(),
                        offset,
                        20,
                    )
                    .direction(direction),
                );
            }
        }
    }

    pub(crate) fn request_wallet_secret(&mut self, password: &str) {
        self.settings_request(
            "wallet_secret",
            Priority::High,
            td::get_ton_wallet_secret_phrase(password.to_owned()),
        );
    }

    /// 用户名收款人解析第一步：searchPublicChat(@用户名)。
    ///
    /// 回包分支见 handle_settings_response 的 `"chat" if key == "ton_recipient"`：
    /// 拿到 user id 后再发 getUserTonWalletAddresses（第二步，key `ton_recipient_addr`）。
    fn begin_wallet_recipient_resolve(&mut self, username: &str) {
        // 清掉上一轮的解析结果：换收款人后绝不能用旧地址转账（钱会发错人）。
        self.reset_wallet_recipient();
        let username = username.trim().trim_start_matches('@').to_owned();
        if username.is_empty() {
            self.fail_wallet_recipient("请输入收款人的 Telegram 用户名");
            return;
        }
        self.settings.wallet_extra.send_resolving = true;
        self.settings.wallet_extra.send_note = Some("正在解析收款人…".to_owned());
        self.settings_request(
            "ton_recipient",
            Priority::High,
            td::search_public_chat(username),
        );
        // 队列去重命中（同一用户名在飞）：不再重复发，但界面仍要让用户看到进度。
        if self.queue.contains("settings:ton_recipient") {
            return;
        }
    }

    /// 清掉用户名收款人解析结果（关弹窗 / 切模式 / 改用户名 / 发送成功时调用）。
    fn reset_wallet_recipient(&mut self) {
        let extra = &mut self.settings.wallet_extra;
        extra.send_resolved_user_id = 0;
        extra.send_resolved_address.clear();
        extra.send_resolving = false;
        extra.send_note = None;
    }

    /// 解析失败：清在飞态 + 弹窗里留中文原因 + toast + 日志（V3）。
    ///
    /// 为什么不只靠 toast：toast 会自己消失，而这条原因要留在弹窗里贴着输入框，
    /// 用户改用户名之前一直可见。
    fn fail_wallet_recipient(&mut self, reason: &str) {
        let extra = &mut self.settings.wallet_extra;
        extra.send_resolving = false;
        extra.send_resolved_user_id = 0;
        extra.send_resolved_address.clear();
        extra.send_note = Some(reason.to_owned());
        crate::ui::components::toast::error(reason.to_owned());
        eprintln!("[wallet] 收款人解析失败：{reason}");
    }

    /// 转账 / 解析失败分类：决定弹窗留不留，并给出中文原因。
    ///
    /// 评论不可用 / 转账进行中 / 无权限这三类是「换个参数再试」的错误，
    /// 弹窗留着可重试；其它错误（余额不足、地址非法、未知失败）一律关窗 —— 否则
    /// 用户很可能在同一个弹窗里反复点「发送」，二次转账是真实资金损失。
    fn handle_wallet_failure(&mut self, message: &str) {
        // 解析阶段失败 = 还没开始转账，弹窗本来就开着，只清结果、留原因（可以改了再试）。
        if self.settings.wallet_extra.send_resolving {
            let text = crate::i18n::tr_named("收款人解析失败：{message}", &[("message", message)]);
            self.settings.wallet_extra.send_resolving = false;
            self.settings.wallet_extra.send_resolved_user_id = 0;
            self.settings.wallet_extra.send_resolved_address.clear();
            self.settings.wallet_extra.send_note = Some(text.clone());
            crate::ui::components::toast::error(text);
            eprintln!("[wallet] 收款人解析失败：{message}");
            return;
        }
        let text = crate::i18n::tr_named("转账失败：{message}", &[("message", message)]);
        let retryable = ["COMMENT_UNAVAILABLE", "IN_PROGRESS", "ACCESS_DENIED"]
            .iter()
            .any(|code| message.contains(code));
        if retryable {
            self.settings.wallet_extra.send_note = Some(text);
        } else {
            self.reset_wallet_recipient();
            self.settings.wallet_extra.send_open = false;
            crate::ui::components::toast::error(text);
        }
        eprintln!("[wallet] 转账失败：{message}");
    }
    /// 发起转账。
    ///
    /// `nanograms` 是解析阶段用 `srv::parse_gram_nanograms` 算好的整数最小单位，
    /// 这里再不做任何浮点换算：金额是钱，f64 在 10^-9 精度上会丢位（见那个函数的注释）。
    pub(crate) fn send_wallet_transfer(
        &mut self,
        user_id: i64,
        address: &str,
        nanograms: i64,
        comment: &str,
    ) {
        // 执行端再判一次（V1 的第二层防御）：页面可能被别处直达命令绕过，
        // 或地址在解析后失效；这里不合法就 toast 拒绝，绝不把坏请求发出去。
        if address.trim().is_empty() {
            crate::ui::components::toast::error("收款地址为空，无法转账");
            eprintln!("[wallet] 拒绝转账：地址为空 user_id={user_id}");
            return;
        }
        if nanograms <= 0 {
            crate::ui::components::toast::error("转账金额必须大于 0");
            eprintln!("[wallet] 拒绝转账：金额为 {nanograms} user_id={user_id}");
            return;
        }
        // 最小转账额来自 TDLib 选项（nanogram）；没拿到就当没有下限，由 TDLib 自己拒绝。
        let minimum = self
            .server
            .option_i64("ton_wallet_transfer_amount_min")
            .unwrap_or(0);
        let balance = self.server.wallet.state.gram_amount;
        // 手续费无法在客户端算准（与 gasless 档位、链上状态有关），传 0 跳过那一项；
        // 其余三项按顺序判定。
        if let Some(block) = srv::ton_transfer_block(nanograms, minimum, balance, 0) {
            let reason = match block {
                srv::TonTransferBlock::NotFunded => "钱包余额为 0，请先充值",
                srv::TonTransferBlock::BelowMinimum => "金额低于 TON 钱包的最小转账额",
                srv::TonTransferBlock::ExceedsBalance => "金额超过可用余额",
                srv::TonTransferBlock::ExceedsBalanceWithFee => "金额加手续费超过可用余额",
            };
            crate::ui::components::toast::error(reason);
            // 校验类失败都是「改了参数再试」，弹窗留在原地并写明原因。
            self.settings.wallet_extra.send_note = Some(reason.to_owned());
            eprintln!("[wallet] 拒绝转账：{reason}（金额 {nanograms} nanogram，余额 {balance}）");
            return;
        }
        self.settings_request(
            "wallet_send",
            Priority::High,
            td::send_ton_wallet_transfer(
                user_id,
                address.to_owned(),
                nanograms,
                comment.to_owned(),
                false,
                0,
                String::new(),
                String::new(),
            ),
        );
    }
}

/// 把「档位 + 例外」编码成 TDLib 规则。
///
/// TDLib 文档写明 `userPrivacySettingRules` **按顺序匹配、首个命中生效**，因此例外必须排在
/// 基线之前；排在 allowAll / restrictAll 之后永远匹配不到，等于例外根本没生效。
///
/// 同时按档位裁剪：「所有人」档没有可放行的对象（只发排除名单），「没人」档没有可排除的对象
/// （只发放行名单；有放行条目时不再补 restrictAll——其余人默认就是拒绝）。
fn privacy_rules_with(
    visibility: Visibility,
    allow_users: &[i64],
    deny_users: &[i64],
) -> td::UserPrivacySettingRules {
    let mut rules = Vec::new();
    if visibility != Visibility::Everyone && !allow_users.is_empty() {
        rules.push(
            td::UserPrivacySettingRule::userPrivacySettingRuleAllowUsers {
                user_ids: allow_users.to_vec(),
            },
        );
    }
    if visibility != Visibility::Nobody && !deny_users.is_empty() {
        rules.push(
            td::UserPrivacySettingRule::userPrivacySettingRuleRestrictUsers {
                user_ids: deny_users.to_vec(),
            },
        );
    }
    match visibility {
        Visibility::Everyone => {
            rules.push(td::UserPrivacySettingRule::userPrivacySettingRuleAllowAll)
        }
        Visibility::Contacts => {
            rules.push(td::UserPrivacySettingRule::userPrivacySettingRuleAllowContacts)
        }
        Visibility::Nobody => {
            if rules.is_empty() {
                rules.push(td::UserPrivacySettingRule::userPrivacySettingRuleRestrictAll);
            }
        }
    }
    td::UserPrivacySettingRules::userPrivacySettingRules { rules }
}

#[cfg(test)]
mod privacy_rules_tests {
    use super::*;

    fn tags(rules: &td::UserPrivacySettingRules) -> Vec<String> {
        let td::UserPrivacySettingRules::userPrivacySettingRules { rules } = rules;
        rules
            .iter()
            .map(|rule| match rule {
                td::UserPrivacySettingRule::userPrivacySettingRuleAllowAll => {
                    "allowAll".to_string()
                }
                td::UserPrivacySettingRule::userPrivacySettingRuleAllowContacts => {
                    "allowContacts".to_string()
                }
                td::UserPrivacySettingRule::userPrivacySettingRuleRestrictAll => {
                    "restrictAll".to_string()
                }
                td::UserPrivacySettingRule::userPrivacySettingRuleAllowUsers { user_ids } => {
                    format!("allowUsers{user_ids:?}")
                }
                td::UserPrivacySettingRule::userPrivacySettingRuleRestrictUsers { user_ids } => {
                    format!("restrictUsers{user_ids:?}")
                }
                _ => "other".to_string(),
            })
            .collect()
    }

    /// 所有人 + 排除名单：排除规则必须排在 allowAll 之前，否则首个命中就是 allowAll。
    #[test]
    fn everyone_keeps_only_deny_exceptions_before_allow_all() {
        let rules = privacy_rules_with(Visibility::Everyone, &[7], &[9]);
        assert_eq!(tags(&rules), vec!["restrictUsers[9]", "allowAll"]);
    }

    /// 联系人：总是/从不两块都要，且都在 allowContacts 之前。
    #[test]
    fn contacts_keeps_both_exception_lists_before_allow_contacts() {
        let rules = privacy_rules_with(Visibility::Contacts, &[7], &[9]);
        assert_eq!(
            tags(&rules),
            vec!["allowUsers[7]", "restrictUsers[9]", "allowContacts"]
        );
    }

    /// 没人 + 放行名单：只发 allowUsers，不补 restrictAll（否则首个命中会把放行也挡掉）。
    #[test]
    fn nobody_keeps_only_allow_exceptions_without_restrict_all() {
        let rules = privacy_rules_with(Visibility::Nobody, &[7], &[9]);
        assert_eq!(tags(&rules), vec!["allowUsers[7]"]);
    }

    /// 没人 + 没有放行名单：才是 restrictAll。
    #[test]
    fn nobody_without_exceptions_restricts_all() {
        let rules = privacy_rules_with(Visibility::Nobody, &[], &[]);
        assert_eq!(tags(&rules), vec!["restrictAll"]);
    }

    /// 所有人 + 没有排除名单：只有 allowAll。
    #[test]
    fn everyone_without_exceptions_allows_all() {
        let rules = privacy_rules_with(Visibility::Everyone, &[], &[]);
        assert_eq!(tags(&rules), vec!["allowAll"]);
    }
}
