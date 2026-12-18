//! TDLib 服务端设置快照。
//!
//! 所有“服务端有权威值”的设置（资料、隐私、通知、会话、文件夹、存储、代理、钱包、
//! Stars、收入）都先落到这里，再投影到设置页使用的视图字段。页面不再自己写 mock。
//!
//! 解析函数按 TDLib JSON 的 @type 分支，字段名与 assets/td_api.tl 对齐；交互动作在
//! src/app/settings_tdlib.rs 里统一发送请求。

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::tdlib::api::td_api as td;

use super::{BlockedUser, DeviceSession, FolderEntry, Transaction, TxPlatform, Visibility};

#[derive(Debug, Clone, Default)]
pub struct PageLoads {
    loading: HashSet<&'static str>,
    loaded: HashSet<&'static str>,
    failed: HashMap<&'static str, PageLoadFailure>,
    requests: HashMap<&'static str, HashSet<String>>,
    loading_since: HashMap<&'static str, f64>,
}

#[derive(Debug, Clone)]
pub struct PageLoadFailure {
    pub message: String,
    pub retry_at: f64,
}

impl PageLoads {
    pub fn is_loaded(&self, key: &'static str) -> bool {
        self.loaded.contains(key)
    }
    pub fn is_loading(&self, key: &'static str) -> bool {
        self.loading.contains(key)
    }

    pub fn can_load(&mut self, key: &'static str, now: f64) -> bool {
        if self.loaded.contains(key) {
            return false;
        }
        if self.loading.contains(key) {
            let started = self.loading_since.get(key).copied().unwrap_or(now);
            if now - started < 20.0 {
                return false;
            }
            self.clear_key(key);
        }
        self.failed
            .get(key)
            .map(|failure| failure.retry_at <= now)
            .unwrap_or(true)
    }

    pub fn mark_loading(&mut self, key: &'static str, now: f64) {
        self.failed.remove(key);
        self.loading.insert(key);
        self.requests.insert(key, HashSet::new());
        self.loading_since.insert(key, now);
    }

    pub fn note_request(&mut self, page: &'static str, request: &str) {
        if self.loading.contains(page) {
            self.requests
                .entry(page)
                .or_default()
                .insert(request.to_owned());
        }
    }

    pub fn pending(&self, page: &'static str) -> usize {
        self.requests.get(page).map(HashSet::len).unwrap_or(0)
    }

    pub fn note_response(&mut self, request: &str) {
        let mut completed = Vec::new();
        for (page, requests) in &mut self.requests {
            if requests.remove(request) && requests.is_empty() {
                completed.push(*page);
            }
        }
        for page in completed {
            self.mark_loaded(page);
        }
    }

    pub fn fail_request(&mut self, request: &str, message: String, retry_at: f64) {
        let pages: Vec<&'static str> = self
            .requests
            .iter()
            .filter(|(_, requests)| requests.contains(request))
            .map(|(page, _)| *page)
            .collect();
        for page in pages {
            self.mark_failed(page, message.clone(), retry_at);
        }
    }

    pub fn mark_loaded(&mut self, key: &'static str) {
        self.loading.remove(key);
        self.loading_since.remove(key);
        self.requests.remove(key);
        self.failed.remove(key);
        self.loaded.insert(key);
    }

    pub fn mark_failed(&mut self, key: &'static str, message: String, retry_at: f64) {
        self.loading.remove(key);
        self.loading_since.remove(key);
        self.requests.remove(key);
        self.failed
            .insert(key, PageLoadFailure { message, retry_at });
    }

    pub fn failure(&self, key: &'static str) -> Option<&PageLoadFailure> {
        self.failed.get(key)
    }

    pub fn clear_key(&mut self, key: &'static str) {
        self.loading.remove(key);
        self.loading_since.remove(key);
        self.loaded.remove(key);
        self.requests.remove(key);
        self.failed.remove(key);
    }

    pub fn clear(&mut self) {
        self.loading.clear();
        self.loading_since.clear();
        self.loaded.clear();
        self.requests.clear();
        self.failed.clear();
    }
}

#[cfg(test)]
mod page_load_tests {
    use super::PageLoads;

    #[test]
    fn loads_aggregate_requests_and_retry_after_timeout() {
        let mut loads = PageLoads::default();
        assert!(loads.can_load("privacy", 0.0));
        loads.mark_loading("privacy", 0.0);
        loads.note_request("privacy", "rules");
        loads.note_request("privacy", "password");
        loads.note_request("privacy", "rules");
        assert!(!loads.can_load("privacy", 19.0));
        loads.note_response("rules");
        assert!(loads.is_loading("privacy"));
        loads.note_response("password");
        assert!(loads.is_loaded("privacy"));
        assert!(!loads.can_load("privacy", 100.0));

        loads.clear_key("privacy");
        loads.mark_loading("privacy", 100.0);
        loads.note_request("privacy", "rules");
        assert!(loads.can_load("privacy", 120.0));
        assert!(!loads.is_loading("privacy"));
    }

    #[test]
    fn shared_request_completes_every_waiting_page_once() {
        let mut loads = PageLoads::default();
        loads.mark_loading("privacy", 0.0);
        loads.note_request("privacy", "option:shared");
        loads.mark_loading("advanced", 0.0);
        loads.note_request("advanced", "option:shared");
        loads.note_response("option:shared");
        assert!(loads.is_loaded("privacy"));
        assert!(loads.is_loaded("advanced"));
        loads.note_response("option:shared");
        assert!(loads.is_loaded("privacy"));
        assert!(loads.is_loaded("advanced"));
    }

    #[test]
    fn failures_back_off_and_can_be_manually_cleared() {
        let mut loads = PageLoads::default();
        loads.mark_failed("wallet", "offline".to_owned(), 10.0);
        assert!(!loads.can_load("wallet", 9.0));
        assert!(loads.can_load("wallet", 10.0));
        assert_eq!(
            loads
                .failure("wallet")
                .map(|failure| failure.message.as_str()),
            Some("offline")
        );
        loads.clear_key("wallet");
        assert!(loads.failure("wallet").is_none());
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProfileSnapshot {
    pub loaded: bool,
    pub full_loaded: bool,
    pub user_id: i64,
    pub first_name: String,
    pub last_name: String,
    pub username: String,
    pub phone: String,
    /// TDLib `getPhoneNumberInfo` 的权威本地化格式（`phoneNumberInfo`）。
    ///
    /// `None` = 还没请求或请求失败：界面只显示 `phone` 原样（先回落原始值）。
    pub phone_info: Option<PhoneInfo>,
    pub bio: String,
    pub birthday: Option<Birthday>,
    pub personal_chat_id: i64,
    pub active_usernames: Vec<String>,
    pub disabled_usernames: Vec<String>,
    pub can_be_called: bool,
    pub supports_video_calls: bool,
    pub has_private_calls: bool,
    pub has_private_forwards: bool,
    pub has_restricted_voice_and_video_note_messages: bool,
    pub gift_count: i32,
    pub group_in_common_count: i32,
    pub has_business: bool,
    pub business_hours_timezone: String,
    pub business_hours: Vec<(i32, i32)>,
    pub business_address: String,
    pub business_bot_user_id: i64,
    pub business_bot_loaded: bool,
    pub business_bot: Option<td::BusinessConnectedBot>,
}

/// TDLib `phoneNumberInfo`：号码的国际格式化结果与匿名号标记。
///
/// 字段对照 td_api.tl:5142 —— `country_calling_code` + `formatted_phone_number`
/// 拼成展示串
/// `is_anonymous` 用于标注匿名号。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneInfo {
    /// 国际区号（不带 `+`，如 `86`）。
    pub country_calling_code: String,
    /// 号码分组后的本地格式（TDLib 用 `-` 分隔分组）。
    pub formatted_phone_number: String,
    /// 匿名号（`getPhoneNumberInfo.is_anonymous`）。
    pub is_anonymous: bool,
}

impl PhoneInfo {
    /// `phoneNumberInfo` JSON → 展示数据。给的号码不是这套字段时返回 None。
    pub fn from_json(value: &Value) -> Option<Self> {
        let formatted = value
            .get("formatted_phone_number")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let code = value
            .get("country_calling_code")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if formatted.is_empty() {
            return None;
        }
        Some(Self {
            country_calling_code: code,
            formatted_phone_number: formatted,
            is_anonymous: value
                .get("is_anonymous")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    /// 展示串：`+区号 分组号码`（TDLib 的 `-` 换成空格）。
    pub fn display(&self) -> String {
        let grouped = self.formatted_phone_number.replace('-', " ");
        if self.country_calling_code.is_empty() {
            grouped
        } else {
            format!("+{} {}", self.country_calling_code, grouped)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Birthday {
    pub day: i32,
    pub month: i32,
    pub year: i32,
}

impl ProfileSnapshot {
    /// 入站一律走 JSON 实现（typed 内核已移除）。
    pub fn apply_user(&mut self, user: &Value) {
        self.apply_user_legacy(user);
    }

    fn apply_user_legacy(&mut self, user: &Value) {
        self.loaded = true;
        self.user_id = user.get("id").and_then(int_of).unwrap_or(self.user_id);
        self.first_name = str_field(user, "first_name");
        self.last_name = str_field(user, "last_name");
        self.username = user
            .pointer("/usernames/editable_username")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        self.phone = str_field(user, "phone_number");
        if let Some(usernames) = user.get("usernames") {
            self.active_usernames = string_array(usernames.get("active_usernames"));
            self.disabled_usernames = string_array(usernames.get("disabled_usernames"));
        }
    }

    /// 入站一律走 JSON 实现（typed 内核已移除）。
    pub fn apply_full(&mut self, full: &Value) {
        self.apply_full_legacy(full);
    }

    /// 业务信息投影：opening_hours 优先于 local_opening_hours。
    fn apply_business_info_json(&mut self, info: Option<&Value>) {
        let info = info.filter(|value| value.is_object());
        self.has_business = info.is_some();
        self.business_hours_timezone.clear();
        self.business_hours.clear();
        self.business_address.clear();
        let Some(info) = info else {
            return;
        };
        let hours = info
            .get("opening_hours")
            .filter(|value| value.is_object())
            .or_else(|| {
                info.get("local_opening_hours")
                    .filter(|value| value.is_object())
            });
        if let Some(hours) = hours {
            self.business_hours_timezone = str_field(hours, "time_zone_id");
            self.business_hours = hours
                .get("opening_hours")
                .and_then(Value::as_array)
                .map(|intervals| {
                    intervals
                        .iter()
                        .filter_map(|interval| {
                            Some((
                                int_of(interval.get("start_minute")?)? as i32,
                                int_of(interval.get("end_minute")?)? as i32,
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
        }
        if let Some(location) = info.get("location").filter(|value| value.is_object()) {
            self.business_address = str_field(location, "address");
        }
    }

    fn apply_full_legacy(&mut self, full: &Value) {
        self.full_loaded = true;
        self.bio = formatted_text(full.get("bio"));
        self.birthday = full.get("birthdate").and_then(parse_birthday);
        self.personal_chat_id = full.get("personal_chat_id").and_then(int_of).unwrap_or(0);
        self.can_be_called = bool_field(full, "can_be_called");
        self.supports_video_calls = bool_field(full, "supports_video_calls");
        self.has_private_calls = bool_field(full, "has_private_calls");
        self.has_private_forwards = bool_field(full, "has_private_forwards");
        self.has_restricted_voice_and_video_note_messages =
            bool_field(full, "has_restricted_voice_and_video_note_messages");
        self.gift_count = int_field(full, "gift_count") as i32;
        self.group_in_common_count = int_field(full, "group_in_common_count") as i32;
        self.apply_business_info_json(full.get("business_info"));
    }

    pub fn display_name(&self) -> String {
        format!("{} {}", self.first_name, self.last_name)
            .trim()
            .to_owned()
    }

    pub fn birthday_text(&self) -> String {
        self.birthday.map(|b| b.to_text()).unwrap_or_default()
    }
}

impl Birthday {
    pub fn to_text(self) -> String {
        if self.year > 0 {
            format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
        } else {
            format!("{:02}-{:02}", self.month, self.day)
        }
    }
}

#[cfg(test)]
mod phone_info_tests {
    use super::PhoneInfo;
    use serde_json::json;

    #[test]
    fn formats_number_with_calling_code() {
        // td_api.tl:5142 phoneNumberInfo：区号不带 +，号码用 - 分组。
        let info = PhoneInfo::from_json(&json!({
            "@type": "phoneNumberInfo",
            "country_calling_code": "86",
            "formatted_phone_number": "138-0013-8000",
            "is_anonymous": false,
        }))
        .expect("phoneNumberInfo 应能解析");
        // 展示串保持一致：`+区号 分组号码`（- 换空格）。
        assert_eq!(info.display(), "+86 138 0013 8000");
        assert!(!info.is_anonymous);
    }

    #[test]
    fn anonymous_number_is_flagged() {
        let info = PhoneInfo::from_json(&json!({
            "country_calling_code": "1",
            "formatted_phone_number": "415-555-2671",
            "is_anonymous": true,
        }))
        .expect("phoneNumberInfo 应能解析");
        assert!(info.is_anonymous);
    }

    #[test]
    fn missing_formatting_is_rejected() {
        // 没有 formatted_phone_number（或空串）时不能当成「已格式化」：界面要回落原始号码。
        assert!(PhoneInfo::from_json(&json!({})).is_none());
        assert!(PhoneInfo::from_json(&json!({ "formatted_phone_number": "  " })).is_none());
    }

    #[test]
    fn empty_calling_code_keeps_local_format() {
        let info = PhoneInfo::from_json(&json!({ "formatted_phone_number": "138-0013-8000" }))
            .expect("只有号码也要能解析");
        assert_eq!(info.display(), "138 0013 8000");
    }
}

fn parse_birthday(value: &Value) -> Option<Birthday> {
    Some(Birthday {
        day: int_field(value, "day") as i32,
        month: int_field(value, "month") as i32,
        year: int_field(value, "year") as i32,
    })
}

/// 单条隐私规则。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PrivacyRule {
    #[default]
    Unknown,
    AllowAll,
    AllowContacts,
    AllowBots,
    AllowPremium,
    AllowUsers(Vec<i64>),
    AllowChats(Vec<i64>),
    RestrictAll,
    RestrictContacts,
    RestrictBots,
    RestrictUsers(Vec<i64>),
    RestrictChats(Vec<i64>),
}

impl PrivacyRule {
    pub fn is_allow(&self) -> bool {
        matches!(
            self,
            Self::AllowAll
                | Self::AllowContacts
                | Self::AllowBots
                | Self::AllowPremium
                | Self::AllowUsers(_)
                | Self::AllowChats(_)
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct PrivacyRules {
    pub rules: Vec<PrivacyRule>,
}

impl PrivacyRules {
    /// 入站一律走 JSON 实现（typed 内核已移除）。
    pub fn from_json(value: &Value) -> Self {
        Self::from_json_legacy(value)
    }

    pub fn from_json_legacy(value: &Value) -> Self {
        let rules = value
            .get("rules")
            .and_then(Value::as_array)
            .map(|rules| rules.iter().filter_map(parse_privacy_rule_legacy).collect())
            .unwrap_or_default();
        Self { rules }
    }

    /// 主可见性：优先 allowAll / allowContacts / allowPremium / restrictAll。
    pub fn visibility(&self) -> Visibility {
        if self
            .rules
            .iter()
            .any(|rule| matches!(rule, PrivacyRule::AllowAll))
        {
            return Visibility::Everyone;
        }
        if self
            .rules
            .iter()
            .any(|rule| matches!(rule, PrivacyRule::RestrictAll))
        {
            return Visibility::Nobody;
        }
        if self.rules.iter().any(|rule| {
            matches!(
                rule,
                PrivacyRule::AllowContacts | PrivacyRule::AllowBots | PrivacyRule::AllowPremium
            )
        }) {
            return Visibility::Contacts;
        }
        if self.rules.iter().any(|rule| {
            matches!(
                rule,
                PrivacyRule::RestrictContacts
                    | PrivacyRule::RestrictBots
                    | PrivacyRule::RestrictUsers(_)
                    | PrivacyRule::RestrictChats(_)
            )
        }) {
            return Visibility::Nobody;
        }
        Visibility::Everyone
    }

    pub fn allowed_users(&self) -> Vec<i64> {
        let mut out = Vec::new();
        for rule in &self.rules {
            if let PrivacyRule::AllowUsers(ids) = rule {
                out.extend(ids.iter().copied());
            }
        }
        out
    }

    pub fn restricted_users(&self) -> Vec<i64> {
        let mut out = Vec::new();
        for rule in &self.rules {
            if let PrivacyRule::RestrictUsers(ids) = rule {
                out.extend(ids.iter().copied());
            }
        }
        out
    }

    pub fn allowed_chats(&self) -> Vec<i64> {
        let mut out = Vec::new();
        for rule in &self.rules {
            if let PrivacyRule::AllowChats(ids) = rule {
                out.extend(ids.iter().copied());
            }
        }
        out
    }

    pub fn restricted_chats(&self) -> Vec<i64> {
        let mut out = Vec::new();
        for rule in &self.rules {
            if let PrivacyRule::RestrictChats(ids) = rule {
                out.extend(ids.iter().copied());
            }
        }
        out
    }
}

fn parse_privacy_rule_legacy(value: &Value) -> Option<PrivacyRule> {
    let kind = value.get("@type").and_then(Value::as_str)?;
    Some(match kind {
        "userPrivacySettingRuleAllowAll" => PrivacyRule::AllowAll,
        "userPrivacySettingRuleAllowContacts" => PrivacyRule::AllowContacts,
        "userPrivacySettingRuleAllowBots" => PrivacyRule::AllowBots,
        "userPrivacySettingRuleAllowPremiumUsers" => PrivacyRule::AllowPremium,
        "userPrivacySettingRuleAllowUsers" => {
            PrivacyRule::AllowUsers(i64_array(value.get("user_ids")))
        }
        "userPrivacySettingRuleAllowChatMembers" => {
            PrivacyRule::AllowChats(i64_array(value.get("chat_ids")))
        }
        "userPrivacySettingRuleRestrictAll" => PrivacyRule::RestrictAll,
        "userPrivacySettingRuleRestrictContacts" => PrivacyRule::RestrictContacts,
        "userPrivacySettingRuleRestrictBots" => PrivacyRule::RestrictBots,
        "userPrivacySettingRuleRestrictUsers" => {
            PrivacyRule::RestrictUsers(i64_array(value.get("user_ids")))
        }
        "userPrivacySettingRuleRestrictChatMembers" => {
            PrivacyRule::RestrictChats(i64_array(value.get("chat_ids")))
        }
        _ => PrivacyRule::Unknown,
    })
}

/// 被屏蔽的发送者。
#[derive(Debug, Clone, Default)]
pub struct BlockedSenderInfo {
    pub id: i64,
    pub is_chat: bool,
    pub name: String,
    pub username: String,
}

#[derive(Debug, Clone, Default)]
pub struct PasswordSnapshot {
    pub loaded: bool,
    pub has_password: bool,
    pub hint: String,
    pub has_recovery_email: bool,
    pub login_email_pattern: String,
    pub pending_reset_date: i32,
}

#[derive(Debug, Clone, Default)]
pub struct PrivacySnapshot {
    pub loaded: bool,
    pub rules: HashMap<&'static str, PrivacyRules>,
    pub blocked: Vec<BlockedSenderInfo>,
    pub blocked_total: i32,
    pub password: PasswordSnapshot,
    pub account_ttl_days: Option<u32>,
    pub auto_delete_seconds: Option<i32>,
    pub show_read_date: Option<bool>,
    pub can_ignore_sensitive: bool,
    pub ignore_sensitive: bool,
}

impl PrivacySnapshot {
    pub fn rules(&self, setting: &'static str) -> Option<&PrivacyRules> {
        self.rules.get(setting)
    }
}

/// 通知作用域：0 私聊 / 1 群组 / 2 频道。
#[derive(Debug, Clone)]
pub struct ScopeNotification {
    pub mute_for: i32,
    pub sound_id: i64,
    pub show_preview: bool,
    pub use_default_mute_stories: bool,
    pub mute_stories: bool,
    pub story_sound_id: i64,
    pub show_story_poster: bool,
    pub disable_pinned_message_notifications: bool,
    pub disable_mention_notifications: bool,
}

impl Default for ScopeNotification {
    fn default() -> Self {
        Self {
            mute_for: 0,
            sound_id: 0,
            show_preview: true,
            use_default_mute_stories: false,
            mute_stories: false,
            story_sound_id: 0,
            show_story_poster: true,
            disable_pinned_message_notifications: false,
            disable_mention_notifications: false,
        }
    }
}

impl ScopeNotification {
    /// 入站一律走 JSON 实现（typed 内核已移除）。
    pub fn from_json(value: &Value) -> Self {
        Self::from_json_legacy(value)
    }

    pub fn from_json_legacy(value: &Value) -> Self {
        Self {
            mute_for: int_field(value, "mute_for") as i32,
            sound_id: int_field(value, "sound_id"),
            show_preview: bool_field(value, "show_preview"),
            use_default_mute_stories: bool_field(value, "use_default_mute_stories"),
            mute_stories: bool_field(value, "mute_stories"),
            story_sound_id: int_field(value, "story_sound_id"),
            show_story_poster: bool_field(value, "show_story_poster"),
            disable_pinned_message_notifications: bool_field(
                value,
                "disable_pinned_message_notifications",
            ),
            disable_mention_notifications: bool_field(value, "disable_mention_notifications"),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct NotificationsSnapshot {
    pub loaded: bool,
    /// 私聊 / 群组 / 频道
    pub scopes: [ScopeNotification; 3],
    pub group_count_max: i32,
    pub group_size_max: i32,
}

#[derive(Debug, Clone, Default)]
pub struct SessionInfo {
    pub id: i64,
    pub is_current: bool,
    pub is_password_pending: bool,
    pub is_unconfirmed: bool,
    pub can_accept_secret_chats: bool,
    pub can_accept_calls: bool,
    pub device_model: String,
    pub platform: String,
    pub system_version: String,
    pub application_name: String,
    pub application_version: String,
    pub ip_address: String,
    pub location: String,
    pub last_active_date: i64,
    pub log_in_date: i64,
    pub device_type: String,
}

impl SessionInfo {
    /// 入站一律走 JSON 实现（typed 内核已移除）。
    pub fn from_json(value: &Value) -> Self {
        Self::from_json_legacy(value)
    }

    pub fn from_json_legacy(value: &Value) -> Self {
        Self {
            id: int_field(value, "id"),
            is_current: bool_field(value, "is_current"),
            is_password_pending: bool_field(value, "is_password_pending"),
            is_unconfirmed: bool_field(value, "is_unconfirmed"),
            can_accept_secret_chats: bool_field(value, "can_accept_secret_chats"),
            can_accept_calls: bool_field(value, "can_accept_calls"),
            device_model: str_field(value, "device_model"),
            platform: str_field(value, "platform"),
            system_version: str_field(value, "system_version"),
            application_name: str_field(value, "application_name"),
            application_version: str_field(value, "application_version"),
            ip_address: str_field(value, "ip_address"),
            location: str_field(value, "location"),
            last_active_date: int_field(value, "last_active_date"),
            log_in_date: int_field(value, "log_in_date"),
            device_type: value
                .get("device_type")
                .and_then(|v| v.get("@type"))
                .and_then(Value::as_str)
                .unwrap_or("sessionDeviceTypeUnknown")
                .to_owned(),
        }
    }

    pub fn title(&self) -> String {
        let mut parts = Vec::new();
        if !self.device_model.trim().is_empty() {
            parts.push(self.device_model.trim().to_owned());
        }
        if !self.platform().is_empty() {
            parts.push(self.platform());
        }
        if parts.is_empty() {
            if !self.application_name.trim().is_empty() {
                parts.push(self.application_name.trim().to_owned());
            } else {
                parts.push(crate::i18n::tr("OtherSessions", "其他会话"));
            }
        }
        parts.join(" · ")
    }

    pub fn platform(&self) -> String {
        match self.device_type.as_str() {
            "sessionDeviceTypeAndroid" => "Android".to_owned(),
            "sessionDeviceTypeIos" => "iOS".to_owned(),
            "sessionDeviceTypeWindows" => "Windows".to_owned(),
            "sessionDeviceTypeMac" => "macOS".to_owned(),
            "sessionDeviceTypeLinux" => "Linux".to_owned(),
            "sessionDeviceTypeWeb" => "Web".to_owned(),
            "sessionDeviceTypeUnknown" => self.platform.clone(),
            _ => self.platform.clone(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SessionsSnapshot {
    pub loaded: bool,
    pub sessions: Vec<SessionInfo>,
    pub inactive_ttl_days: i32,
}

#[derive(Debug, Clone, Default)]
pub struct FolderSnapshot {
    pub loaded: bool,
    pub folders: Vec<FolderEntry>,
    pub main_position: i32,
    pub tags_enabled: bool,
    pub details: HashMap<i32, Value>,
    pub invite_links: HashMap<i32, Vec<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct FastStorage {
    pub loaded: bool,
    pub files_size: i64,
    pub file_count: i32,
    pub database_size: i64,
    pub language_pack_database_size: i64,
    pub log_size: i64,
}

#[derive(Debug, Clone, Default)]
pub struct StorageTypeStat {
    pub file_type: String,
    pub size: i64,
    pub count: i32,
}

#[derive(Debug, Clone, Default)]
pub struct ChatStorageStat {
    pub chat_id: i64,
    pub size: i64,
    pub count: i32,
    pub by_type: Vec<StorageTypeStat>,
}

#[derive(Debug, Clone, Default)]
pub struct StorageStats {
    pub loaded: bool,
    pub size: i64,
    pub count: i32,
    pub by_chat: Vec<ChatStorageStat>,
}

#[derive(Debug, Clone, Default)]
pub struct NetworkSnapshot {
    pub loaded: bool,
    pub since_date: i64,
    pub received: i64,
    pub sent: i64,
    pub calls: i64,
}

#[derive(Debug, Clone, Default)]
pub struct AutoDownload {
    pub enabled: bool,
    pub max_photo_size: i32,
    pub max_video_size: i64,
    pub max_other_size: i64,
    pub video_upload_bitrate: i32,
    pub preload_large_videos: bool,
    pub preload_next_audio: bool,
    pub preload_stories: bool,
    pub use_less_data_for_calls: bool,
}

impl AutoDownload {
    pub fn from_json(value: &Value) -> Self {
        Self::from_json_legacy(value)
    }

    pub fn from_json_legacy(value: &Value) -> Self {
        Self {
            enabled: bool_field(value, "is_auto_download_enabled"),
            max_photo_size: int_field(value, "max_photo_file_size") as i32,
            max_video_size: int_field(value, "max_video_file_size"),
            max_other_size: int_field(value, "max_other_file_size"),
            video_upload_bitrate: int_field(value, "video_upload_bitrate") as i32,
            preload_large_videos: bool_field(value, "preload_large_videos"),
            preload_next_audio: bool_field(value, "preload_next_audio"),
            preload_stories: bool_field(value, "preload_stories"),
            use_less_data_for_calls: bool_field(value, "use_less_data_for_calls"),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct StorageSnapshot {
    pub fast: FastStorage,
    pub stats: StorageStats,
    pub network: NetworkSnapshot,
    /// 0 移动网络 / 1 Wi-Fi / 2 漫游
    pub auto_download: [AutoDownload; 3],
    pub auto_download_loaded: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ProxyInfo {
    pub id: i32,
    pub server: String,
    pub port: i32,
    pub kind: usize,
    pub username: String,
    pub password: String,
    pub secret: String,
    pub path: String,
    pub comment: String,
    pub enabled: bool,
    pub last_used_date: i32,
}

impl ProxyInfo {
    /// 入站一律走 JSON 实现（typed 内核已移除）。
    pub fn from_json(value: &Value) -> Option<Self> {
        Self::from_json_legacy(value)
    }

    pub fn from_json_legacy(value: &Value) -> Option<Self> {
        let proxy = value.get("proxy")?;
        let kind = proxy.get("type").and_then(|t| t.get("@type"))?.as_str()?;
        let type_obj = proxy.get("type");
        let (kind_index, username, password, secret, path) = match kind {
            "proxyTypeSocks5" => (
                0,
                str_field(type_obj.unwrap(), "username"),
                str_field(type_obj.unwrap(), "password"),
                String::new(),
                String::new(),
            ),
            "proxyTypeHttp" => (
                1,
                str_field(type_obj.unwrap(), "username"),
                str_field(type_obj.unwrap(), "password"),
                String::new(),
                String::new(),
            ),
            "proxyTypeMtproto" => (
                2,
                String::new(),
                String::new(),
                str_field(type_obj.unwrap(), "secret"),
                String::new(),
            ),
            "proxyTypeWeb" => (
                3,
                String::new(),
                String::new(),
                str_field(type_obj.unwrap(), "secret"),
                str_field(type_obj.unwrap(), "path"),
            ),
            _ => return None,
        };
        Some(Self {
            id: int_field(value, "id") as i32,
            server: str_field(proxy, "server"),
            port: int_field(proxy, "port") as i32,
            kind: kind_index,
            username,
            password,
            secret,
            path,
            comment: str_field(value, "comment"),
            enabled: bool_field(value, "is_enabled"),
            last_used_date: int_field(value, "last_used_date") as i32,
        })
    }

    pub fn address(&self) -> String {
        if self.server.is_empty() {
            String::new()
        } else if self.port > 0 {
            format!("{}:{}", self.server, self.port)
        } else {
            self.server.clone()
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            0 => "SOCKS5",
            1 => "HTTP",
            2 => "MTProto",
            3 => "Web",
            _ => "SOCKS5",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProxySnapshot {
    pub loaded: bool,
    pub list: Vec<ProxyInfo>,
    pub enabled_id: i32,
}

#[derive(Debug, Clone, Default)]
pub struct WalletState {
    pub loaded: bool,
    pub present: bool,
    pub address: String,
    pub gram_amount: i64,
    pub is_being_created: bool,
    pub is_backup_enabled: bool,
    pub can_enable_backup: bool,
    pub can_export_phrase: bool,
}

impl WalletState {
    /// 入站一律走 JSON 实现（typed 内核已移除）。
    pub fn from_json(value: &Value) -> Self {
        Self::from_json_legacy(value)
    }

    pub fn from_json_legacy(value: &Value) -> Self {
        Self {
            loaded: true,
            present: !str_field(value, "address").is_empty(),
            address: str_field(value, "address"),
            gram_amount: int_field(value, "gram_amount"),
            is_being_created: bool_field(value, "is_being_created"),
            is_backup_enabled: bool_field(value, "is_backup_enabled"),
            can_enable_backup: bool_field(value, "can_enable_backup"),
            can_export_phrase: bool_field(value, "can_export_phrase"),
        }
    }

    pub fn grams(&self) -> f64 {
        self.gram_amount as f64 / 1_000_000_000.0
    }

    pub fn balance_text(&self) -> String {
        format_gram(self.grams())
    }
}

#[derive(Debug, Clone, Default)]
pub struct WalletTransactionInfo {
    pub id: String,
    pub peer_address: String,
    pub peer_user_id: i64,
    pub peer_domain: String,
    pub date: i32,
    pub fee_amount: i64,
    pub state: String,
    pub kind: String,
    pub amount: i64,
    pub comment: String,
    pub is_outgoing: bool,
    pub failed: bool,
}

impl WalletTransactionInfo {
    /// 入站一律走 JSON 实现（typed 内核已移除）。
    pub fn from_json(value: &Value) -> Self {
        Self::from_json_legacy(value)
    }

    pub fn from_json_legacy(value: &Value) -> Self {
        let kind = value
            .get("type")
            .and_then(|t| t.get("@type"))
            .and_then(Value::as_str)
            .unwrap_or("tonWalletTransactionTypeUnsupported")
            .to_owned();
        let type_obj = value.get("type");
        let mut amount = 0i64;
        let mut comment = String::new();
        let mut is_outgoing = false;
        if let Some(type_obj) = type_obj {
            match kind.as_str() {
                "tonWalletTransactionTypeTransfer" => {
                    amount = int_field(type_obj, "amount");
                    comment = str_field(type_obj, "comment");
                }
                "tonWalletTransactionTypeOnRampDeposit" => {
                    amount = int_field(type_obj, "amount");
                }
                "tonWalletTransactionTypeNftTransfer" => {
                    is_outgoing = bool_field(type_obj, "is_outgoing");
                    comment = str_field(type_obj, "comment");
                }
                "tonWalletTransactionTypeTelegramGiftTransfer" => {
                    is_outgoing = bool_field(type_obj, "is_outgoing");
                }
                _ => {}
            }
        }
        let state = value
            .get("state")
            .and_then(|s| s.get("@type"))
            .and_then(Value::as_str)
            .unwrap_or("tonWalletTransactionStatePending")
            .to_owned();
        Self {
            id: str_field(value, "id"),
            peer_address: str_field(value, "peer_address"),
            peer_user_id: int_field(value, "peer_user_id"),
            peer_domain: str_field(value, "peer_domain"),
            date: int_field(value, "date") as i32,
            fee_amount: int_field(value, "fee_amount"),
            failed: state == "tonWalletTransactionStateFailed",
            state,
            kind,
            amount,
            comment,
            is_outgoing,
        }
    }

    pub fn grams(&self) -> f64 {
        self.amount as f64 / 1_000_000_000.0
    }
}

#[derive(Debug, Clone, Default)]
pub struct NftInfo {
    pub address: String,
    pub name: String,
    pub description: String,
    pub collection: String,
    pub index: String,
    pub image_file_id: i32,
}

impl NftInfo {
    /// 入站一律走 JSON 实现（typed 内核已移除）。
    pub fn from_json(value: &Value) -> Self {
        Self::from_json_legacy(value)
    }

    pub fn from_json_legacy(value: &Value) -> Self {
        Self {
            address: str_field(value, "address"),
            name: str_field(value, "name"),
            description: str_field(value, "description"),
            collection: str_field(value, "collection_address"),
            index: str_field(value, "index"),
            image_file_id: value
                .pointer("/image/photo/id")
                .and_then(int_of)
                .unwrap_or(0) as i32,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct WalletSnapshot {
    pub generation: u64,
    pub state: WalletState,
    pub unavailable: bool,
    pub transactions: Vec<WalletTransactionInfo>,
    pub incoming_next_offset: String,
    pub outgoing_next_offset: String,
    pub incoming_loaded: bool,
    pub outgoing_loaded: bool,
    pub nfts: Vec<NftInfo>,
    pub nfts_next_offset: String,
    pub gasless_left: i32,
    pub gasless_reset_date: i32,
}

#[derive(Debug, Clone, Default)]
pub struct StarTransactionInfo {
    pub id: String,
    pub amount: i64,
    pub nanostar_amount: i32,
    pub is_refund: bool,
    pub date: i32,
    pub kind: String,
    /// 交易对方 user id（0 = 无）。
    pub peer_user_id: i64,
    /// 交易对方 chat id（0 = 无）。
    pub peer_chat_id: i64,
    /// 礼物 / 付费消息条数（star 交易明细用）。
    pub message_count: i32,
    /// 请求条数（稀有礼物 / 抽奖等）。
    pub request_count: i32,
    /// 平台抽成（千分比）。
    pub commission_per_mille: i32,
    /// Telegram 拿走的那部分 Star 数（type.commission_star_amount；0 = 没有）。
    pub commission_stars: i64,
    /// 同一笔抽成的小数部分（纳米星；0.15 里的 .15）。
    pub commission_nanos: i32,
    /// 交易里的礼物贴纸：普通礼物 `gift.sticker`、升级礼物 `upgraded_gift.model.sticker`、
    /// 收到星星 / Premium 的 `sticker`。详情弹窗的礼物插图直接放这段 TGS。
    pub gift: Option<crate::store::message::StickerItem>,
}

impl StarTransactionInfo {
    /// 入站一律走 JSON 实现（typed 内核已移除）。
    pub fn from_json(value: &Value) -> Self {
        Self::from_json_legacy(value)
    }

    pub fn from_json_legacy(value: &Value) -> Self {
        Self {
            peer_user_id: star_tx_peer(value.get("type")).0,
            peer_chat_id: star_tx_peer(value.get("type")).1,
            message_count: star_tx_type_int(value, "message_count"),
            request_count: star_tx_type_int(value, "request_count"),
            commission_per_mille: star_tx_type_int(value, "commission_per_mille"),
            commission_stars: star_tx_commission_stars(value),
            commission_nanos: star_tx_commission_nanos(value),
            gift: star_tx_gift(value.get("type")),
            id: str_field(value, "id"),
            amount: value
                .pointer("/star_amount/star_count")
                .and_then(int_of)
                .unwrap_or(0),
            nanostar_amount: value
                .pointer("/star_amount/nanostar_count")
                .and_then(int_of)
                .unwrap_or(0) as i32,
            is_refund: bool_field(value, "is_refund"),
            date: int_field(value, "date") as i32,
            kind: value
                .get("type")
                .and_then(|t| t.get("@type"))
                .and_then(Value::as_str)
                .unwrap_or("starTransactionTypeUnsupported")
                .to_owned(),
        }
    }
}

/// `type` 里的整数字段（message_count / request_count / commission_per_mille）。
fn star_tx_type_int(value: &Value, field: &str) -> i32 {
    value
        .get("type")
        .and_then(|ty| ty.get(field))
        .and_then(int_of)
        .unwrap_or(0) as i32
}

/// `type.commission_star_amount` 里的整数 Star 数（付费消息 / 付费回应的抽成）。
fn star_tx_commission_stars(value: &Value) -> i64 {
    value
        .pointer("/type/commission_star_amount/star_count")
        .and_then(int_of)
        .unwrap_or(0)
}

/// 抽成里的小数部分（纳米星）。
fn star_tx_commission_nanos(value: &Value) -> i32 {
    value
        .pointer("/type/commission_star_amount/nanostar_count")
        .and_then(int_of)
        .unwrap_or(0) as i32
}

/// 交易里的礼物贴纸。
///
/// 三种位置：普通礼物 `type.gift.sticker`、升级礼物 `type.upgraded_gift.model.sticker`
/// （也有 `symbol.sticker` 的图案层）、收到星星 / Premium 的 `type.sticker`。
/// 贴纸本身由 `sticker_item_from_json` 归一，画的时候再按 `file_id` 下 TGS。
fn star_tx_gift(ty: Option<&Value>) -> Option<crate::store::message::StickerItem> {
    let ty = ty?;
    let sticker = ty
        .pointer("/gift/sticker")
        .or_else(|| ty.pointer("/upgraded_gift/model/sticker"))
        .or_else(|| ty.pointer("/upgraded_gift/symbol/sticker"))
        .or_else(|| ty.get("sticker"))?;
    let item = crate::store::message::sticker_item_from_json(sticker);
    // 没有任何可画的东西（没文件、没本地路径、没缩略图）就当没有贴纸。
    let usable = item.file_id > 0 || item.local_path.is_some() || item.thumbnail.is_some();
    usable.then_some(item)
}

/// 交易对方（用户 / 频道）的 id：`(user_id, chat_id)`，两者都 0 表示平台交易。
///
/// TDLib 的 `starTransaction` 没有统一的 partner 字段：对方藏在各自的 `type` 里，
/// 有的直接是 `user_id` / `chat_id`，有的是 `MessageSender`（`sender_id` / `owner_id`）。
/// 列表标题与详情「来自」「到」行要显示「谁和我做了这笔交易」，这里统一归一成
/// 一对 id，投影到视图时再去 users / chats 缓存里取名字和头像。
fn star_tx_peer(ty: Option<&Value>) -> (i64, i64) {
    let Some(ty) = ty else {
        return (0, 0);
    };
    let id_of = |field: &str| ty.get(field).and_then(int_of).unwrap_or(0);
    let sender_of = |field: &str| -> (i64, i64) {
        let Some(sender) = ty.get(field) else {
            return (0, 0);
        };
        match sender.get("@type").and_then(Value::as_str) {
            Some("messageSenderUser") => (int_field(sender, "user_id"), 0),
            Some("messageSenderChat") => (0, int_field(sender, "chat_id")),
            _ => (0, 0),
        }
    };
    match ty.get("@type").and_then(Value::as_str).unwrap_or_default() {
        // 直接带对方用户 id 的类型（收到 / 卖给谁）。
        "starTransactionTypeUserDeposit"
        | "starTransactionTypePremiumPurchase"
        | "starTransactionTypeBotInvoicePurchase"
        | "starTransactionTypeBotInvoiceSale"
        | "starTransactionTypeBotPaidMediaPurchase"
        | "starTransactionTypeBotPaidMediaSale"
        | "starTransactionTypeBotSubscriptionPurchase"
        | "starTransactionTypeBotSubscriptionSale"
        | "starTransactionTypeBusinessBotTransferReceive"
        | "starTransactionTypeBusinessBotTransferSend"
        | "starTransactionTypeChannelSubscriptionSale"
        | "starTransactionTypeChannelPaidMediaSale"
        | "starTransactionTypeChannelPaidReactionReceive"
        | "starTransactionTypeGiftSale"
        | "starTransactionTypeGiftUpgrade"
        | "starTransactionTypeSuggestedPostPaymentReceive"
        | "starTransactionTypeUpgradedGiftPurchase"
        | "starTransactionTypeUpgradedGiftSale" => (id_of("user_id"), 0),
        // 直接带频道 / 群 id 的类型（花在哪个频道）。
        "starTransactionTypeAffiliateProgramCommission"
        | "starTransactionTypeChannelPaidMediaPurchase"
        | "starTransactionTypeChannelPaidReactionSend"
        | "starTransactionTypeChannelSubscriptionPurchase"
        | "starTransactionTypeGiveawayDeposit"
        | "starTransactionTypePaidGroupCallMessageSend"
        | "starTransactionTypePaidGroupCallReactionSend"
        | "starTransactionTypePaidMessageSend"
        | "starTransactionTypeSuggestedPostPaymentSend" => (0, id_of("chat_id")),
        // 发送方 / 所有者是 MessageSender（可能是用户，也可能是频道）。
        "starTransactionTypePaidMessageReceive"
        | "starTransactionTypePaidGroupCallMessageReceive"
        | "starTransactionTypePaidGroupCallReactionReceive" => sender_of("sender_id"),
        "starTransactionTypeGiftPurchase"
        | "starTransactionTypeGiftAuctionBid"
        | "starTransactionTypeGiftTransfer"
        | "starTransactionTypeGiftUpgradePurchase"
        | "starTransactionTypeGiftOriginalDetailsDrop" => sender_of("owner_id"),
        _ => (0, 0),
    }
}

#[derive(Debug, Clone, Default)]
pub struct StarPlanInfo {
    pub stars: i64,
    pub amount: i64,
    pub currency: String,
    pub is_additional: bool,
}

impl StarPlanInfo {
    /// 入站一律走 JSON 实现（typed 内核已移除）。
    pub fn from_json(value: &Value) -> Self {
        Self::from_json_legacy(value)
    }

    pub fn from_json_legacy(value: &Value) -> Self {
        Self {
            stars: int_field(value, "star_count"),
            amount: int_field(value, "amount"),
            currency: str_field(value, "currency"),
            is_additional: bool_field(value, "is_additional"),
        }
    }

    pub fn price_text(&self) -> String {
        let major = self.amount as f64 / 100.0;
        match self.currency.as_str() {
            "USD" => format!("US$ {major:.2}"),
            "EUR" => format!("€ {major:.2}"),
            "CNY" => format!("¥ {major:.2}"),
            "RUB" => format!("₽ {major:.2}"),
            other if other.is_empty() => format!("{major:.2}"),
            other => format!("{major:.2} {other}"),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct StarsSnapshot {
    pub generation: u64,
    pub loaded: bool,
    pub balance: i64,
    pub transactions: Vec<StarTransactionInfo>,
    pub incoming_next_offset: String,
    pub outgoing_next_offset: String,
    pub incoming_loaded: bool,
    pub outgoing_loaded: bool,
    pub options: Vec<StarPlanInfo>,
    pub pending_purchase: Option<StarPlanInfo>,
    pub withdrawal_enabled: bool,
    pub withdrawal_min: i64,
    pub withdrawal_max: i64,
}

#[derive(Debug, Clone, Default)]
pub struct RevenueSnapshot {
    pub loaded: bool,
    pub total_gram: i64,
    pub current_gram: i64,
    pub available_gram: i64,
    pub total_stars: i64,
    pub current_stars: i64,
    pub available_stars: i64,
    pub withdrawal_enabled: bool,
    pub usd_rate: f64,
    pub next_withdrawal_in: i32,
}

/// 全部服务端设置快照。
#[derive(Debug, Clone, Default)]
pub struct ServerSettings {
    pub profile: ProfileSnapshot,
    pub privacy: PrivacySnapshot,
    pub notifications: NotificationsSnapshot,
    pub sessions: SessionsSnapshot,
    pub folders: FolderSnapshot,
    pub storage: StorageSnapshot,
    pub proxies: ProxySnapshot,
    pub wallet: WalletSnapshot,
    pub stars: StarsSnapshot,
    pub revenue: RevenueSnapshot,
    pub options: HashMap<String, String>,
    pub loads: PageLoads,
}

impl ServerSettings {
    pub fn option(&self, name: &str) -> Option<&str> {
        self.options.get(name).map(String::as_str)
    }

    pub fn option_bool(&self, name: &str) -> Option<bool> {
        match self.option(name)? {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }

    pub fn option_i64(&self, name: &str) -> Option<i64> {
        self.option(name)?.parse().ok()
    }

    pub fn option_string(&self, name: &str) -> Option<&str> {
        self.option(name)
    }
}

// ── 解析 ───────────────────────────────────────────────────────

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_option_value(value: &Value) -> String {
    parse_option_value_legacy(value)
}

fn parse_option_value_legacy(value: &Value) -> String {
    let kind = value
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "optionValueBoolean" => value
            .get("value")
            .and_then(Value::as_bool)
            .map(|v| if v { "true" } else { "false" })
            .unwrap_or_default()
            .to_owned(),
        "optionValueInteger" => value
            .get("value")
            .and_then(int_of)
            .map(|v| v.to_string())
            .unwrap_or_default(),
        "optionValueString" => str_field(value, "value"),
        "optionValueEmpty" => String::new(),
        _ => String::new(),
    }
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_blocked_senders(value: &Value) -> Vec<BlockedSenderInfo> {
    parse_blocked_senders_legacy(value)
}

fn parse_blocked_senders_legacy(value: &Value) -> Vec<BlockedSenderInfo> {
    value
        .get("senders")
        .and_then(Value::as_array)
        .map(|senders| {
            senders
                .iter()
                .filter_map(|sender| match sender.get("@type").and_then(Value::as_str) {
                    Some("messageSenderUser") => Some(BlockedSenderInfo {
                        id: int_field(sender, "user_id"),
                        is_chat: false,
                        ..Default::default()
                    }),
                    Some("messageSenderChat") => Some(BlockedSenderInfo {
                        id: int_field(sender, "chat_id"),
                        is_chat: true,
                        ..Default::default()
                    }),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 被屏蔽发送者总数（messageSenders.total_count）。
pub fn parse_blocked_total(value: &Value) -> i32 {
    int_field(value, "total_count") as i32
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_sessions(value: &Value) -> SessionsSnapshot {
    parse_sessions_legacy(value)
}

fn parse_sessions_legacy(value: &Value) -> SessionsSnapshot {
    let sessions = value
        .get("sessions")
        .and_then(Value::as_array)
        .map(|sessions| {
            sessions
                .iter()
                .map(SessionInfo::from_json)
                // 当前设备即使没有 id 也要保留；其它没有 id 的会话丢弃。
                .filter(|s| s.id != 0 || s.is_current)
                .collect()
        })
        .unwrap_or_default();
    SessionsSnapshot {
        loaded: true,
        sessions,
        inactive_ttl_days: int_field(value, "inactive_session_ttl_days") as i32,
    }
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_chat_folders(value: &Value) -> FolderSnapshot {
    parse_chat_folders_legacy(value)
}

fn parse_chat_folders_legacy(value: &Value) -> FolderSnapshot {
    let mut folders = Vec::new();
    let mut details = HashMap::new();
    if let Some(list) = value.get("chat_folders").and_then(Value::as_array) {
        for (index, info) in list.iter().enumerate() {
            let id = int_field(info, "id") as i32;
            let name = info
                .pointer("/name/text/text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let icon = info
                .pointer("/icon/name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let color_id = int_field(info, "color_id") as i32;
            details.insert(id, info.clone());
            folders.push(FolderEntry {
                id,
                name,
                icon: icon_index(&icon),
                color_id,
                chats: 0,
                included: true,
                icon_name: icon,
                is_shareable: bool_field(info, "is_shareable"),
                has_invite_links: bool_field(info, "has_my_invite_links"),
                ..Default::default()
            });
            let _ = index;
        }
    }
    FolderSnapshot {
        loaded: true,
        folders,
        main_position: int_field(value, "main_chat_list_position") as i32,
        tags_enabled: bool_field(value, "are_tags_enabled"),
        details,
        invite_links: HashMap::new(),
    }
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_storage_fast(value: &Value) -> FastStorage {
    parse_storage_fast_legacy(value)
}

fn parse_storage_fast_legacy(value: &Value) -> FastStorage {
    FastStorage {
        loaded: true,
        files_size: int_field(value, "files_size"),
        file_count: int_field(value, "file_count") as i32,
        database_size: int_field(value, "database_size"),
        language_pack_database_size: int_field(value, "language_pack_database_size"),
        log_size: int_field(value, "log_size"),
    }
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_storage_stats(value: &Value) -> StorageStats {
    parse_storage_stats_legacy(value)
}

fn parse_storage_stats_legacy(value: &Value) -> StorageStats {
    let mut by_chat = Vec::new();
    if let Some(chats) = value.get("by_chat").and_then(Value::as_array) {
        for chat in chats {
            let by_type = chat
                .get("by_file_type")
                .and_then(Value::as_array)
                .map(|types| {
                    types
                        .iter()
                        .map(|row| StorageTypeStat {
                            file_type: row
                                .get("file_type")
                                .and_then(|t| t.get("@type"))
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            size: int_field(row, "size"),
                            count: int_field(row, "count") as i32,
                        })
                        .collect()
                })
                .unwrap_or_default();
            by_chat.push(ChatStorageStat {
                chat_id: int_field(chat, "chat_id"),
                size: int_field(chat, "size"),
                count: int_field(chat, "count") as i32,
                by_type,
            });
        }
    }
    StorageStats {
        loaded: true,
        size: int_field(value, "size"),
        count: int_field(value, "count") as i32,
        by_chat,
    }
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_network(value: &Value) -> NetworkSnapshot {
    parse_network_legacy(value)
}

fn parse_network_legacy(value: &Value) -> NetworkSnapshot {
    let mut received = 0i64;
    let mut sent = 0i64;
    let mut calls = 0i64;
    if let Some(entries) = value.get("entries").and_then(Value::as_array) {
        for entry in entries {
            received += int_field(entry, "received_bytes");
            sent += int_field(entry, "sent_bytes");
            if entry
                .get("@type")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind == "networkStatisticsEntryCall")
            {
                calls += double_seconds(entry, "duration");
            }
        }
    }
    NetworkSnapshot {
        loaded: true,
        since_date: int_field(value, "since_date"),
        received,
        sent,
        calls,
    }
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_auto_download_presets(value: &Value) -> [AutoDownload; 3] {
    parse_auto_download_presets_legacy(value)
}

fn parse_auto_download_presets_legacy(value: &Value) -> [AutoDownload; 3] {
    let low = value
        .get("low")
        .map(AutoDownload::from_json)
        .unwrap_or_default();
    let medium = value
        .get("medium")
        .map(AutoDownload::from_json)
        .unwrap_or_default();
    let high = value
        .get("high")
        .map(AutoDownload::from_json)
        .unwrap_or_default();
    [low, medium, high]
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_proxies(value: &Value) -> Vec<ProxyInfo> {
    parse_proxies_legacy(value)
}

fn parse_proxies_legacy(value: &Value) -> Vec<ProxyInfo> {
    value
        .get("proxies")
        .and_then(Value::as_array)
        .map(|proxies| proxies.iter().filter_map(ProxyInfo::from_json).collect())
        .unwrap_or_default()
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
///
/// 注意：getTonTransactions 的响应是 tonTransactions（TonTransaction，字段不同），
pub fn parse_ton_transactions(value: &Value) -> (i64, Vec<WalletTransactionInfo>, String) {
    parse_ton_transactions_legacy(value)
}

fn parse_ton_transactions_legacy(value: &Value) -> (i64, Vec<WalletTransactionInfo>, String) {
    let gram_amount = int_field(value, "gram_amount");
    let txs = value
        .get("transactions")
        .and_then(Value::as_array)
        .map(|list| list.iter().map(WalletTransactionInfo::from_json).collect())
        .unwrap_or_default();
    (gram_amount, txs, str_field(value, "next_offset"))
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_ton_nfts(value: &Value) -> (Vec<NftInfo>, String) {
    parse_ton_nfts_legacy(value)
}

fn parse_ton_nfts_legacy(value: &Value) -> (Vec<NftInfo>, String) {
    let list = value
        .get("nfts")
        .and_then(Value::as_array)
        .map(|list| list.iter().map(NftInfo::from_json).collect())
        .unwrap_or_default();
    (list, str_field(value, "next_offset"))
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_star_transactions(value: &Value) -> (i64, Vec<StarTransactionInfo>, String) {
    parse_star_transactions_legacy(value)
}

fn parse_star_transactions_legacy(value: &Value) -> (i64, Vec<StarTransactionInfo>, String) {
    let balance = value
        .pointer("/star_amount/star_count")
        .and_then(int_of)
        .unwrap_or(0);
    let txs = value
        .get("transactions")
        .and_then(Value::as_array)
        .map(|list| list.iter().map(StarTransactionInfo::from_json).collect())
        .unwrap_or_default();
    (balance, txs, str_field(value, "next_offset"))
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_star_options(value: &Value) -> Vec<StarPlanInfo> {
    parse_star_options_legacy(value)
}

fn parse_star_options_legacy(value: &Value) -> Vec<StarPlanInfo> {
    value
        .get("options")
        .and_then(Value::as_array)
        .map(|list| list.iter().map(StarPlanInfo::from_json).collect())
        .unwrap_or_default()
}

/// 入站一律走 JSON 实现（typed 内核已移除）。
pub fn parse_star_revenue(value: &Value) -> RevenueSnapshot {
    parse_star_revenue_legacy(value)
}

fn parse_star_revenue_legacy(value: &Value) -> RevenueSnapshot {
    let status = value.get("status");
    RevenueSnapshot {
        loaded: true,
        total_stars: status
            .and_then(|s| s.pointer("/total_amount/star_count"))
            .and_then(int_of)
            .unwrap_or(0),
        current_stars: status
            .and_then(|s| s.pointer("/current_amount/star_count"))
            .and_then(int_of)
            .unwrap_or(0),
        available_stars: status
            .and_then(|s| s.pointer("/available_amount/star_count"))
            .and_then(int_of)
            .unwrap_or(0),
        withdrawal_enabled: status
            .and_then(|s| s.get("withdrawal_enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        next_withdrawal_in: status
            .and_then(|s| s.get("next_withdrawal_in"))
            .and_then(int_of)
            .unwrap_or(0) as i32,
        usd_rate: value.get("usd_rate").and_then(Value::as_f64).unwrap_or(0.0),
        ..Default::default()
    }
}

// ── 入站 JSON 解析小工具 ───────────────────────────────────────

impl PasswordSnapshot {
    /// 入站一律走 JSON 实现（typed 内核已移除）。
    pub fn from_json(value: &Value) -> Self {
        Self::from_json_legacy(value)
    }

    pub fn from_json_legacy(value: &Value) -> Self {
        Self {
            loaded: true,
            has_password: bool_field(value, "has_password"),
            hint: str_field(value, "password_hint"),
            has_recovery_email: bool_field(value, "has_recovery_email_address"),
            login_email_pattern: str_field(value, "login_email_address_pattern"),
            pending_reset_date: int_field(value, "pending_reset_date") as i32,
        }
    }
}

/// count 响应（Count.count）。
pub fn parse_count(value: &Value) -> i32 {
    int_field(value, "count") as i32
}

/// accountTtl.days（负数按 0）。
pub fn parse_account_ttl_days(value: &Value) -> u32 {
    int_field(value, "days").max(0) as u32
}

/// messageAutoDeleteTime.time。
pub fn parse_auto_delete_seconds(value: &Value) -> i32 {
    int_field(value, "time") as i32
}

/// HttpUrl.url。
pub fn parse_http_url(value: &Value) -> String {
    str_field(value, "url")
}

fn double_seconds(value: &Value, key: &str) -> i64 {
    match value.get(key) {
        Some(Value::Number(number)) => number
            .as_f64()
            .map(|seconds| {
                if seconds.fract() == 0.0 {
                    seconds as i64
                } else {
                    0
                }
            })
            .unwrap_or(0),
        Some(other) => int_of(other).unwrap_or(0),
        None => 0,
    }
}

pub fn parse_seconds(value: &Value) -> i64 {
    double_seconds(value, "seconds")
}

/// TonWalletSecretPhrase.secret_phrase。
pub fn parse_secret_phrase(value: &Value) -> String {
    str_field(value, "secret_phrase")
}

/// 私聊 chat 的 user_id（非私聊返回 None）。
pub fn chat_private_user_id(value: &Value) -> Option<i64> {
    chat_private_user_id_legacy(value)
}

fn chat_private_user_id_legacy(value: &Value) -> Option<i64> {
    let kind = value
        .pointer("/type/@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if kind == "chatTypePrivate" {
        // tdjson 会把超出 JS 安全整数范围的 int64 序列化成字符串，两种形态都接受。
        value.pointer("/type/user_id").and_then(int_of)
    } else {
        None
    }
}

/// chat.id（int64 可能以字符串形态出现）。
pub fn chat_id(value: &Value) -> Option<i64> {
    value.get("id").and_then(int_of)
}

// ── 投影到设置页字段 ─────────────────────────────────────────

/// 文件夹图标下标 → TDLib `chatFolderIcon.name`（唯一的表在 `data::folder_icons`）。
pub fn folder_icon_name(index: usize) -> &'static str {
    crate::data::folder_icons::name(index)
}

/// TDLib `chatFolderIcon.name` → 图标下标（未知回到 Custom）。
pub fn icon_index(name: &str) -> usize {
    crate::data::folder_icons::index(name)
}

pub fn format_gram(value: f64) -> String {
    let digits = if value != 0.0 && value.abs() < 1.0 {
        4
    } else {
        2
    };
    let mut text = format!("{:.1$}", value, digits);
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

/// Unix 秒 → "今天 14:02" / "昨天 09:18" / "11 月 18 日"。
pub fn tx_date_text(timestamp: i64) -> String {
    if timestamp <= 0 {
        return String::new();
    }
    let now = crate::store::models::unix_now();
    let day = 86_400i64;
    let today = civil_from_days(now.div_euclid(day));
    let date = civil_from_days(timestamp.div_euclid(day));
    let hh = (timestamp.rem_euclid(day)) / 3600;
    let mm = (timestamp.rem_euclid(3600)) / 60;
    if date == today {
        let label = crate::i18n::tr("Today", "今天");
        format!("{label} {hh:02}:{mm:02}")
    } else if date == civil_from_days((now - day).div_euclid(day)) {
        let label = crate::i18n::tr("Yesterday", "昨天");
        format!("{label} {hh:02}:{mm:02}")
    } else {
        format!(
            "{}{:02} 月 {:02} 日",
            if date.0 != today.0 {
                format!("{} ", date.0)
            } else {
                String::new()
            },
            date.1,
            date.2
        )
    }
}

/// Howard Hinnant 的 civil_from_days：Unix 天数 → (年, 月, 日)。
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

pub fn wallet_tx_to_view(tx: &WalletTransactionInfo) -> Transaction {
    let title = match tx.kind.as_str() {
        "tonWalletTransactionTypeOnRampDeposit" => "充值",
        "tonWalletTransactionTypeTransfer" => {
            if tx.amount >= 0 {
                "收到 Gram"
            } else {
                "转出 Gram"
            }
        }
        "tonWalletTransactionTypeNftTransfer" => "转移收藏品",
        "tonWalletTransactionTypeTelegramGiftTransfer" => "转移礼物",
        "tonWalletTransactionTypeKeyChange" => "更换钱包密钥",
        _ => "Gram 交易",
    };
    let peer = peer_label(tx.peer_user_id, &tx.peer_address, &tx.peer_domain);
    let date = tx_date_text(tx.date as i64);
    let subtitle = if peer.is_empty() {
        date
    } else {
        format!("{peer} · {date}")
    };
    let amount = format_gram(tx.grams().abs());
    Transaction {
        title: if tx.failed {
            format!("{title}（失败）")
        } else {
            title.to_owned()
        },
        subtitle,
        amount: if tx.amount >= 0 {
            format!("+{amount}")
        } else {
            format!("-{amount}")
        },
        positive: tx.amount >= 0,
        platform: platform_for_ton(&tx.kind),
        peer_user_id: tx.peer_user_id,
        peer_chat_id: 0,
        peer_title: String::new(),
        peer_deleted: false,
        photo: None,
        accent: None,
        tx_id: String::new(),
        star_kind: String::new(),
        date_text: String::new(),
        refund: false,
        star_count: 0,
        commission_per_mille: 0,
        full_price: String::new(),
        gift: None,
    }
}

pub fn star_tx_to_view(tx: &StarTransactionInfo) -> Transaction {
    let (title, platform, _peer) = star_tx_title(&tx.kind, tx.amount >= 0);
    let date_text = tx_date_text(tx.date as i64);
    let negative = tx.amount < 0 || (tx.amount == 0 && tx.nanostar_amount < 0);
    Transaction {
        title: title.to_owned(),
        subtitle: date_text.clone(),
        amount: format_star_delta(tx.amount, tx.nanostar_amount),
        positive: !negative,
        platform,
        peer_user_id: tx.peer_user_id,
        peer_chat_id: tx.peer_chat_id,
        peer_title: String::new(),
        peer_deleted: false,
        photo: None,
        accent: None,
        tx_id: tx.id.clone(),
        star_kind: tx.kind.clone(),
        date_text,
        refund: tx.is_refund,
        star_count: if tx.message_count > 0 {
            tx.message_count
        } else {
            tx.request_count
        },
        commission_per_mille: tx.commission_per_mille,
        full_price: star_tx_full_price(tx),
        gift: tx.gift.clone(),
    }
}

/// 原价 = 实际到账 + Telegram 抽成（付费消息 / 付费回应的「原价」行）。
///
/// 抽成是 0.15 这种带纳米星的小数，先把纳米星进位到整数再拼文案，否则
/// 0.85 + 0.15 会显示成 0.85 而不是 1。
fn star_tx_full_price(tx: &StarTransactionInfo) -> String {
    if tx.commission_stars <= 0 && tx.commission_nanos <= 0 {
        return String::new();
    }
    let mut nanos = tx.nanostar_amount.unsigned_abs() + tx.commission_nanos.unsigned_abs();
    let mut carry = 0i64;
    if nanos >= 1_000_000_000 {
        carry = (nanos / 1_000_000_000) as i64;
        nanos %= 1_000_000_000;
    }
    format_star_units(tx.amount.abs() + tx.commission_stars + carry, nanos as i32)
}

/// Star 数量文案：整数部分千分位，纳米星折算成两位小数（`+0.85` 里的 `.85`）。
fn format_star_units(star_count: i64, nanostar_count: i32) -> String {
    let mut whole = star_count.unsigned_abs();
    let mut hundredths = ((nanostar_count.unsigned_abs() as u64) + 5_000_000) / 10_000_000;
    if hundredths >= 100 {
        whole += 1;
        hundredths -= 100;
    }
    let mut text = group_digits(whole);
    if hundredths > 0 {
        if hundredths % 10 == 0 {
            text.push_str(&format!(".{}", hundredths / 10));
        } else {
            text.push_str(&format!(".{hundredths:02}"));
        }
    }
    text
}

/// 交易金额（带符号）：正数补 `+`、负数用 `-`。
fn format_star_delta(star_count: i64, nanostar_count: i32) -> String {
    let negative = star_count < 0 || (star_count == 0 && nanostar_count < 0);
    let text = format_star_units(star_count, nanostar_count);
    if negative {
        format!("-{text}")
    } else {
        format!("+{text}")
    }
}

fn star_tx_title(kind: &str, positive: bool) -> (&'static str, Option<TxPlatform>, String) {
    match kind {
        "starTransactionTypePremiumBotDeposit" => (
            "通过 PremiumBot 充值",
            Some(TxPlatform::Premium),
            String::new(),
        ),
        "starTransactionTypeAppStoreDeposit" => {
            ("App Store 购买", Some(TxPlatform::AppStore), String::new())
        }
        "starTransactionTypeGooglePlayDeposit" => (
            "Google Play 购买",
            Some(TxPlatform::GooglePlay),
            String::new(),
        ),
        "starTransactionTypeFragmentDeposit" => {
            ("Fragment 充值", Some(TxPlatform::Fragment), String::new())
        }
        "starTransactionTypeFragmentWithdrawal" => {
            ("Fragment 提现", Some(TxPlatform::Fragment), String::new())
        }
        "starTransactionTypeTelegramAdsWithdrawal" => {
            ("广告提现", Some(TxPlatform::Ads), String::new())
        }
        "starTransactionTypeTelegramApiUsage" => ("API 用量", Some(TxPlatform::Api), String::new()),
        "starTransactionTypePublicPostSearch" => {
            ("帖子搜索", Some(TxPlatform::Search), String::new())
        }
        "starTransactionTypeGiftPurchase" => ("购买礼物", Some(TxPlatform::Gift), String::new()),
        "starTransactionTypeGiftSale" => ("出售礼物", Some(TxPlatform::Gift), String::new()),
        "starTransactionTypeGiftUpgrade" => ("升级礼物", Some(TxPlatform::Gift), String::new()),
        "starTransactionTypeUserDeposit" => ("收到 Stars", None, String::new()),
        "starTransactionTypeBotInvoiceSale"
        | "starTransactionTypeBotSubscriptionSale"
        | "starTransactionTypeChannelPaidMediaSale"
        | "starTransactionTypePaidMessageReceive"
        | "starTransactionTypePaidGroupCallMessageReceive"
        | "starTransactionTypePaidGroupCallReactionReceive"
        | "starTransactionTypeSuggestedPostPaymentReceive"
        | "starTransactionTypeAffiliateProgramCommission" => ("收到 Stars", None, String::new()),
        "starTransactionTypeBotInvoicePurchase"
        | "starTransactionTypeBotSubscriptionPurchase"
        | "starTransactionTypeChannelPaidMediaPurchase"
        | "starTransactionTypePaidMessageSend"
        | "starTransactionTypePaidGroupCallMessageSend"
        | "starTransactionTypePaidGroupCallReactionSend"
        | "starTransactionTypeSuggestedPostPaymentSend"
        | "starTransactionTypePremiumPurchase" => ("支付 Stars", None, String::new()),
        "starTransactionTypeUnsupported" => ("其他", Some(TxPlatform::Unsupported), String::new()),
        _ if positive => ("收到 Stars", None, String::new()),
        _ => ("支出 Stars", None, String::new()),
    }
}

fn platform_for_ton(kind: &str) -> Option<TxPlatform> {
    match kind {
        "tonWalletTransactionTypeOnRampDeposit" => Some(TxPlatform::Fragment),
        "tonWalletTransactionTypeNftTransfer" => Some(TxPlatform::Gift),
        "tonWalletTransactionTypeTelegramGiftTransfer" => Some(TxPlatform::Gift),
        _ => None,
    }
}

fn peer_label(user_id: i64, address: &str, domain: &str) -> String {
    if !domain.is_empty() {
        format!("@{domain}")
    } else if !address.is_empty() {
        address.to_owned()
    } else if user_id != 0 {
        format!("user {user_id}")
    } else {
        String::new()
    }
}

/// 千分位数字（导出给发送身份提示等文案复用）。
pub(crate) fn group_digits(value: u64) -> String {
    let digits = value.to_string();
    let bytes = digits.as_bytes();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, byte) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(*byte as char);
    }
    out
}

pub fn blocked_to_view(info: &BlockedSenderInfo) -> BlockedUser {
    BlockedUser {
        id: info.id,
        is_chat: info.is_chat,
        name: info.name.clone(),
        username: info.username.clone(),
        // 头像 / 底色由 App 的隐私投影（project_privacy）从 users / chats 缓存补。
        ..BlockedUser::default()
    }
}

pub fn device_to_view(info: &SessionInfo) -> DeviceSession {
    DeviceSession {
        id: info.id,
        name: info.title(),
        platform: info.platform(),
        location: info.location.clone(),
        last_active: if info.is_current {
            crate::i18n::tr("Online", "在线")
        } else {
            tx_date_text(info.last_active_date)
        },
        application: format!(
            "{} {}",
            info.application_name.trim(),
            info.application_version.trim()
        )
        .trim()
        .to_owned(),
        current: info.is_current,
        is_password_pending: info.is_password_pending,
        can_accept_calls: info.can_accept_calls,
        can_accept_secret_chats: info.can_accept_secret_chats,
        ip_address: info.ip_address.clone(),
    }
}

// ── JSON 小工具 ─────────────────────────────────────────────────

pub fn str_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

pub fn bool_field(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// 取 int64 字段。
///
/// tdjson 会把超出 JS 安全整数范围的 int64 序列化成字符串（会话 id、Gram 余额、
/// Star 数量等），只认 `Value::Number` 会全部读成 0：活跃会话被 `id != 0` 过滤光，
/// 钱包 / Stars 余额永远显示 0。这里两种形态都接受。
pub fn int_field(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(int_of).unwrap_or(0)
}

pub fn int_of(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

// ── TON 转账（金额 / 收款人 / 地址）──────────────────────────────

/// Gram 金额解析失败的原因（都对应弹窗里一句明确的中文提示）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TonAmountError {
    /// 空串（用户什么都没填）。
    Empty,
    /// 不是合法的十进制数：负号、逗号、多个小数点、结尾点号、非数字字符。
    NotANumber,
    /// 小数位超过 9 位：Gram 的最小单位是 nanogram（10^-9），再细的位数表示不了。
    TooManyDecimals,
    /// 超出 int64 能表示的 nanogram 范围。
    Overflow,
}

/// Gram 数量字符串 → nanogram（10^-9 Gram）整数。
///
/// 为什么不走 f64：十进制小数在二进制浮点里没有精确表示，`(grams * 1e9).round()`
/// 在边界上会少算 / 多算 1 nanogram，而且超大金额会先溢出成 inf 再被 `as i64`
/// 变成 i64::MAX。金额是钱，不能靠「差不多」，必须全程用整数：
/// 纯字符串切分 + 逐位 checked 运算，最多 9 位小数。
pub fn parse_gram_nanograms(raw: &str) -> Result<i64, TonAmountError> {
    let text = raw.trim();
    if text.is_empty() {
        return Err(TonAmountError::Empty);
    }
    // 允许手输的 "+1.5"；负号直接拒绝（转账金额不能为负）。
    let text = text.strip_prefix('+').unwrap_or(text);
    if text.is_empty() || text.ends_with('.') {
        return Err(TonAmountError::NotANumber);
    }
    let mut parts = text.splitn(2, '.');
    let int_part = parts.next().unwrap_or_default();
    let frac_part = parts.next().unwrap_or_default();
    if (int_part.is_empty() && frac_part.is_empty())
        || !int_part.bytes().all(|byte| byte.is_ascii_digit())
        || !frac_part.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(TonAmountError::NotANumber);
    }
    if frac_part.len() > 9 {
        return Err(TonAmountError::TooManyDecimals);
    }

    let mut scaled: i64 = 0;
    for byte in int_part.bytes() {
        scaled = scaled
            .checked_mul(10)
            .and_then(|value| value.checked_add(i64::from(byte - b'0')))
            .ok_or(TonAmountError::Overflow)?;
    }
    scaled = scaled
        .checked_mul(1_000_000_000)
        .ok_or(TonAmountError::Overflow)?;
    // 小数部分补齐到 9 位，整体当作 nanogram 直接相加（0..=999_999_999，不会溢出）。
    let mut nanos: i64 = 0;
    for index in 0..9 {
        let digit = frac_part
            .as_bytes()
            .get(index)
            .map(|byte| i64::from(byte - b'0'))
            .unwrap_or(0);
        nanos = nanos * 10 + digit;
    }
    scaled.checked_add(nanos).ok_or(TonAmountError::Overflow)
}

/// 转账前校验卡住的原因（顺序：未充值 → 低于下限 → 超余额 → 含手续费超余额）。
///
/// 金额为 0 不算错（另一种提示是「请输入有效金额」，语义不同），因此这里不返回。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TonTransferBlock {
    /// 钱包里没钱（余额 <= 0）：先充值再转账。
    NotFunded,
    /// 低于 TDLib 给出的最小转账额（tonWalletTransferAmountMin）。
    BelowMinimum,
    /// 超过可用余额。
    ExceedsBalance,
    /// 金额没超余额，但加上手续费就超了。
    ExceedsBalanceWithFee,
}

/// 按上述顺序判定这笔转账能不能发；`None` = 可以发。
pub fn ton_transfer_block(
    nanograms: i64,
    minimum: i64,
    balance: i64,
    fee: i64,
) -> Option<TonTransferBlock> {
    if balance <= 0 {
        return Some(TonTransferBlock::NotFunded);
    }
    if nanograms <= 0 {
        return None;
    }
    if minimum > 0 && nanograms < minimum {
        return Some(TonTransferBlock::BelowMinimum);
    }
    if nanograms > balance {
        return Some(TonTransferBlock::ExceedsBalance);
    }
    if fee > 0 && nanograms.saturating_add(fee) > balance {
        return Some(TonTransferBlock::ExceedsBalanceWithFee);
    }
    None
}

/// `searchPublicChat` 回包 `chat` → 私聊对端 user id。
///
/// 只有 `chatTypePrivate` 才有对端：群 / 频道 / 机器人（不是私聊形态时）一律返回
/// `None`，由调用方提示「这不是一个可以用用户名收款的人」。
pub fn private_chat_user_id(chat: &Value) -> Option<i64> {
    if chat.pointer("/type/@type").and_then(Value::as_str) != Some("chatTypePrivate") {
        return None;
    }
    chat.pointer("/type/user_id")
        .and_then(int_of)
        .filter(|user_id| *user_id > 0)
}

/// 一个用户的 TON 钱包地址（`userTonWalletAddress`）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TonWalletAddress {
    pub user_id: i64,
    /// TON 区块链地址（空串 = 该用户没有钱包）。
    pub address: String,
    /// 私密评论用的公钥；全 0 / 空表示「没有公钥」。
    pub public_key: String,
}

/// `getUserTonWalletAddresses` 回包 → 第一个真正带地址的条目。
///
/// TDLib 文档写明：没有 TON 钱包的用户会被**跳过**（或者给一条空地址），
/// 所以不能只看 `addresses` 是否非空，必须挑出 `wallet_address` 非空的条目。
pub fn first_ton_wallet_address(value: &Value) -> Option<TonWalletAddress> {
    value
        .get("addresses")
        .and_then(Value::as_array)
        .and_then(|addresses| {
            addresses.iter().find_map(|entry| {
                let address = str_field(entry, "wallet_address");
                if address.trim().is_empty() {
                    return None;
                }
                Some(TonWalletAddress {
                    user_id: int_field(entry, "user_id"),
                    address,
                    public_key: str_field(entry, "public_key"),
                })
            })
        })
}

/// 公钥是否真的存在。
///
/// TDLib 没拿到公钥时给的不是 null 而是**全 0 的十六进制串**：
/// 空串或全是 0 都算「没有」，此时只能发公开评论。
pub fn public_key_present(public_key: &str) -> bool {
    public_key.trim().bytes().any(|byte| byte != b'0')
}

/// 地址缩写（前 8 后 6），用于弹窗里一行说明；发送永远用完整地址。
pub fn short_ton_address(address: &str) -> String {
    let address = address.trim();
    let chars: Vec<char> = address.chars().collect();
    if chars.len() <= 16 {
        return address.to_owned();
    }
    let head: String = chars.iter().take(8).collect();
    let tail: String = chars.iter().skip(chars.len().saturating_sub(6)).collect();
    format!("{head}…{tail}")
}

/// 地址按 4 字符分组（每行 4 组，组分隔可读）。
pub fn ton_address_groups(address: &str) -> Vec<String> {
    let chars: Vec<char> = address.trim().chars().collect();
    chars
        .chunks(4)
        .map(|chunk| chunk.iter().collect::<String>())
        .collect()
}

pub fn i64_array(value: Option<&Value>) -> Vec<i64> {
    value
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(int_of).collect())
        .unwrap_or_default()
}

pub fn string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn privacy_rules_map_to_visibility_and_exceptions() {
        let rules = PrivacyRules::from_json(&json!({
            "@type": "userPrivacySettingRules",
            "rules": [
                { "@type": "userPrivacySettingRuleAllowContacts" },
                { "@type": "userPrivacySettingRuleRestrictUsers", "user_ids": [7] }
            ]
        }));
        assert_eq!(rules.visibility(), Visibility::Contacts);
        assert_eq!(rules.restricted_users(), vec![7]);

        let all = PrivacyRules::from_json(&json!({
            "@type": "userPrivacySettingRules",
            "rules": [{ "@type": "userPrivacySettingRuleAllowAll" }]
        }));
        assert_eq!(all.visibility(), Visibility::Everyone);
    }

    /// tdjson 会把大 int64 序列化成字符串：活跃会话 id 读成 0 会被整条过滤，
    /// 钱包 / Stars 余额也会永远显示 0。
    #[test]
    fn sessions_and_int64_fields_accept_json_strings() {
        let snapshot = parse_sessions(&json!({
            "sessions": [
                {
                    "id": "1234567890123456789",
                    "is_current": false,
                    "device_model": "Pixel 9",
                    "platform": "Android",
                    "location": "Berlin",
                    "last_active_date": 1_700_000_000
                },
                { "id": 0, "is_current": true }
            ],
            "inactive_session_ttl_days": "180"
        }));
        assert_eq!(snapshot.sessions.len(), 2);
        assert_eq!(snapshot.sessions[0].id, 1_234_567_890_123_456_789);
        // id = 0 是 TDLib 的「当前会话」哨兵，必须保留。
        assert!(snapshot.sessions[1].is_current);
        assert_eq!(snapshot.sessions[1].id, 0);
        assert_eq!(snapshot.sessions[0].location, "Berlin");
        assert_eq!(snapshot.inactive_ttl_days, 180);
        assert_eq!(
            int_field(&json!({ "gram_amount": "1500000000" }), "gram_amount"),
            1_500_000_000
        );
    }

    #[test]
    fn chat_folders_keep_id_name_and_icon() {
        let snapshot = parse_chat_folders(&json!({
            "chat_folders": [{
                "id": 3,
                "name": { "text": { "text": "Work" } },
                "icon": { "name": "Work" },
                "color_id": 2
            }],
            "main_chat_list_position": 1,
            "are_tags_enabled": true
        }));
        assert!(snapshot.loaded);
        assert_eq!(snapshot.folders.len(), 1);
        assert_eq!(snapshot.folders[0].name, "Work");
        assert_eq!(snapshot.folders[0].id, 3);
        assert_eq!(
            snapshot.folders[0].icon,
            crate::data::folder_icons::index("Work")
        );
        assert!(snapshot.tags_enabled);
    }

    #[test]
    fn wallet_transfer_formats_signed_gram() {
        let inbound = WalletTransactionInfo::from_json(&json!({
            "id": "a",
            "peer_user_id": 42,
            "date": 1_700_000_000,
            "fee_amount": 0,
            "state": { "@type": "tonWalletTransactionStateSucceeded" },
            "type": { "@type": "tonWalletTransactionTypeTransfer", "amount": 1_500_000_000 }
        }));
        let view = wallet_tx_to_view(&inbound);
        assert!(view.positive);
        assert_eq!(view.amount, "+1.5");
        assert!(!view.title.contains("失败"));
    }

    #[test]
    fn star_views_split_incoming_and_outgoing() {
        let incoming = star_tx_to_view(&StarTransactionInfo {
            amount: 500,
            date: 1_700_000_000,
            kind: "starTransactionTypeUserDeposit".to_owned(),
            ..Default::default()
        });
        assert!(incoming.positive);
        assert_eq!(incoming.amount, "+500");

        let outgoing = star_tx_to_view(&StarTransactionInfo {
            amount: -250,
            date: 1_700_000_000,
            kind: "starTransactionTypeGiftPurchase".to_owned(),
            ..Default::default()
        });
        assert!(!outgoing.positive);
        assert_eq!(outgoing.amount, "-250");
    }

    /// 对方藏在 type 里：sender_id（MessageSender）/ owner_id（MessageSender）/
    /// user_id / chat_id 四种来源都要归一成 (user_id, chat_id)。
    #[test]
    fn star_tx_peer_resolves_user_chat_and_message_sender() {
        let paid = StarTransactionInfo::from_json(&json!({
            "id": "a",
            "star_amount": { "star_count": 0, "nanostar_count": 850_000_000 },
            "date": 1_700_000_000,
            "type": {
                "@type": "starTransactionTypePaidMessageReceive",
                "sender_id": { "@type": "messageSenderUser", "user_id": 7 },
                "message_count": 1,
                "commission_per_mille": 150,
                "commission_star_amount": { "star_count": 0, "nanostar_count": 150_000_000 }
            }
        }));
        assert_eq!(paid.peer_user_id, 7);
        assert_eq!(paid.peer_chat_id, 0);
        assert_eq!(paid.message_count, 1);
        assert_eq!(paid.commission_per_mille, 150);
        assert_eq!(paid.commission_nanos, 150_000_000);

        let gift = StarTransactionInfo::from_json(&json!({
            "id": "b",
            "star_amount": { "star_count": -50, "nanostar_count": 0 },
            "date": 1_700_000_000,
            "type": {
                "@type": "starTransactionTypeGiftPurchase",
                "owner_id": { "@type": "messageSenderChat", "chat_id": -100123 },
                "gift": { "@type": "gift", "id": 1 }
            }
        }));
        assert_eq!(gift.peer_user_id, 0);
        assert_eq!(gift.peer_chat_id, -100123);

        let platform = StarTransactionInfo::from_json(&json!({
            "id": "c",
            "star_amount": { "star_count": 100, "nanostar_count": 0 },
            "date": 1_700_000_000,
            "type": { "@type": "starTransactionTypeGooglePlayDeposit" }
        }));
        assert_eq!(platform.peer_user_id, 0);
        assert_eq!(platform.peer_chat_id, 0);
    }

    /// 礼物贴纸从三种位置取：gift.sticker / upgraded_gift.model.sticker / type.sticker。
    #[test]
    fn star_tx_gift_reads_sticker_from_each_type() {
        let purchase = StarTransactionInfo::from_json(&json!({
            "id": "g1",
            "star_amount": { "star_count": -50, "nanostar_count": 0 },
            "date": 1_700_000_000,
            "type": {
                "@type": "starTransactionTypeGiftPurchase",
                "owner_id": { "@type": "messageSenderUser", "user_id": 7 },
                "gift": {
                    "@type": "gift",
                    "id": 9,
                    "sticker": {
                        "@type": "sticker",
                        "width": 512,
                        "height": 512,
                        "emoji": "🎁",
                        "format": { "@type": "stickerFormatTgs" },
                        "full_type": { "@type": "stickerFullTypeRegular" },
                        "sticker": { "id": 4242, "size": 1000, "expected_size": 1000 }
                    }
                }
            }
        }));
        assert_eq!(purchase.gift.as_ref().map(|gift| gift.file_id), Some(4242));

        let deposit = StarTransactionInfo::from_json(&json!({
            "id": "g2",
            "star_amount": { "star_count": 50, "nanostar_count": 0 },
            "date": 1_700_000_000,
            "type": {
                "@type": "starTransactionTypeUserDeposit",
                "user_id": 7,
                "sticker": {
                    "@type": "sticker",
                    "width": 512,
                    "height": 512,
                    "emoji": "🎁",
                    "format": { "@type": "stickerFormatTgs" },
                    "full_type": { "@type": "stickerFullTypeRegular" },
                    "sticker": { "id": 777, "size": 1000, "expected_size": 1000 }
                }
            }
        }));
        assert_eq!(deposit.gift.as_ref().map(|gift| gift.file_id), Some(777));

        let platform = StarTransactionInfo::from_json(&json!({
            "id": "g3",
            "star_amount": { "star_count": 100, "nanostar_count": 0 },
            "date": 1_700_000_000,
            "type": { "@type": "starTransactionTypeGooglePlayDeposit" }
        }));
        assert!(platform.gift.is_none());
    }

    /// 纯小数交易（0.85 星）不能因为整数部分为 0 就显示成 +0，原价要含抽成。
    #[test]
    fn star_view_keeps_fraction_and_full_price() {
        let view = star_tx_to_view(&StarTransactionInfo {
            id: String::from("tx1"),
            amount: 0,
            nanostar_amount: 850_000_000,
            kind: String::from("starTransactionTypePaidMessageReceive"),
            peer_user_id: 7,
            message_count: 1,
            commission_per_mille: 150,
            commission_nanos: 150_000_000,
            ..Default::default()
        });
        assert!(view.positive);
        assert_eq!(view.amount, "+0.85");
        assert_eq!(view.tx_id, "tx1");
        assert_eq!(view.star_count, 1);
        assert_eq!(view.full_price, "1");
    }

    /// 没有抽成的交易（礼物转换等）不显示「原价」行。
    #[test]
    fn star_full_price_is_empty_without_commission() {
        let view = star_tx_to_view(&StarTransactionInfo {
            amount: 13,
            kind: String::from("starTransactionTypeGiftSale"),
            ..Default::default()
        });
        assert!(view.full_price.is_empty());
        assert_eq!(view.amount, "+13");
    }

    #[test]
    fn option_value_parses_all_types() {
        assert_eq!(
            parse_option_value(&json!({ "@type": "optionValueBoolean", "value": true })),
            "true"
        );
        assert_eq!(
            parse_option_value(&json!({ "@type": "optionValueInteger", "value": 42 })),
            "42"
        );
        assert_eq!(
            parse_option_value(&json!({ "@type": "optionValueString", "value": "x" })),
            "x"
        );
    }

    #[test]
    fn storage_stats_parse_by_chat_and_file_type() {
        let stats = parse_storage_stats(&json!({
            "@type": "storageStatistics",
            "size": 2048,
            "count": 3,
            "by_chat": [{
                "@type": "storageStatisticsByChat",
                "chat_id": 7,
                "size": 2048,
                "count": 3,
                "by_file_type": [{
                    "@type": "storageStatisticsByFileType",
                    "file_type": { "@type": "fileTypePhoto" },
                    "size": 2048,
                    "count": 3
                }]
            }]
        }));
        assert!(stats.loaded);
        assert_eq!(stats.size, 2048);
        assert_eq!(stats.count, 3);
        assert_eq!(stats.by_chat[0].chat_id, 7);
        assert_eq!(stats.by_chat[0].by_type[0].file_type, "fileTypePhoto");
        assert_eq!(stats.by_chat[0].by_type[0].count, 3);
    }

    #[test]
    fn network_and_seconds_count_integral_doubles() {
        let snapshot = parse_network(&json!({
            "since_date": 1_700_000_000,
            "entries": [
                {
                    "@type": "networkStatisticsEntryCall",
                    "sent_bytes": 10,
                    "received_bytes": 20,
                    "duration": 12.5
                },
                {
                    "@type": "networkStatisticsEntryCall",
                    "sent_bytes": 1,
                    "received_bytes": 2,
                    "duration": 3.0
                },
                {
                    "@type": "networkStatisticsEntryFile",
                    "sent_bytes": 5,
                    "received_bytes": 6,
                    "file_type": { "@type": "fileTypePhoto" }
                }
            ]
        }));
        assert_eq!(snapshot.received, 28);
        assert_eq!(snapshot.sent, 16);
        assert_eq!(snapshot.calls, 3);
        assert_eq!(
            parse_seconds(&json!({ "@type": "seconds", "seconds": 30.0 })),
            30
        );
        assert_eq!(
            parse_seconds(&json!({ "@type": "seconds", "seconds": 0.5 })),
            0
        );
    }

    #[test]
    fn chat_ids_accept_json_strings() {
        assert_eq!(
            chat_private_user_id(&json!({
                "@type": "chat",
                "id": "1234567890123456789",
                "type": {
                    "@type": "chatTypePrivate",
                    "user_id": "1234567890123456789"
                }
            })),
            Some(1_234_567_890_123_456_789)
        );
        assert_eq!(
            chat_private_user_id(&json!({
                "@type": "chat",
                "type": { "@type": "chatTypeBasicGroup" }
            })),
            None
        );
        assert_eq!(chat_id(&json!({ "id": "42" })), Some(42));
    }

    /// 业务信息走纯 JSON 解析：opening_hours 优先，null / 缺失表示没有 business。
    #[test]
    fn full_info_projects_business_from_json() {
        let mut profile = ProfileSnapshot::default();
        profile.apply_full(&json!({
            "bio": { "text": "hi" },
            "birthdate": { "day": 3, "month": 4, "year": 1990 },
            "personal_chat_id": 0,
            "can_be_called": true,
            "supports_video_calls": false,
            "has_private_calls": false,
            "has_private_forwards": false,
            "has_restricted_voice_and_video_note_messages": false,
            "gift_count": 0,
            "group_in_common_count": 0,
            "business_info": {
                "opening_hours": {
                    "time_zone_id": "Europe/Berlin",
                    "opening_hours": [{ "start_minute": 540, "end_minute": 1080 }]
                },
                "local_opening_hours": {
                    "time_zone_id": "Local",
                    "opening_hours": [{ "start_minute": 0, "end_minute": 1 }]
                },
                "location": { "address": "Unter den Linden 1" }
            }
        }));
        assert!(profile.full_loaded);
        assert!(profile.has_business);
        assert_eq!(profile.business_hours_timezone, "Europe/Berlin");
        assert_eq!(profile.business_hours, vec![(540, 1080)]);
        assert_eq!(profile.business_address, "Unter den Linden 1");
        assert_eq!(profile.bio, "hi");
        assert_eq!(
            profile.birthday.map(|birthday| birthday.to_text()),
            Some("1990-04-03".to_owned())
        );
        assert!(profile.can_be_called);
        assert!(!profile.supports_video_calls);

        let mut empty = ProfileSnapshot {
            has_business: true,
            ..Default::default()
        };
        empty.apply_full(&json!({ "business_info": null }));
        assert!(!empty.has_business);
        assert!(empty.business_hours_timezone.is_empty());
    }
}

#[cfg(test)]
mod ton_wallet_input_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gram_amount_parses_into_integer_nanograms() {
        // 允许侧：整数 / 小数 / 前导加号 / 前后空白都要能算成精确的 nanogram。
        assert_eq!(parse_gram_nanograms("1"), Ok(1_000_000_000));
        assert_eq!(parse_gram_nanograms("1.5"), Ok(1_500_000_000));
        assert_eq!(parse_gram_nanograms("0.000000001"), Ok(1));
        assert_eq!(parse_gram_nanograms(" 12.345 "), Ok(12_345_000_000));
        assert_eq!(parse_gram_nanograms("+0.5"), Ok(500_000_000));
        // f64 路线在 0.1 + 0.2 这类小数上会丢位；这里逐位算，必须精确。
        assert_eq!(parse_gram_nanograms("0.29"), Ok(290_000_000));
    }

    #[test]
    fn gram_amount_rejects_bad_input_instead_of_rounding() {
        // 拒绝侧：每一种都必须给出明确原因，不能悄悄当成 0 或四舍五入。
        assert_eq!(parse_gram_nanograms(""), Err(TonAmountError::Empty));
        assert_eq!(parse_gram_nanograms("   "), Err(TonAmountError::Empty));
        assert_eq!(parse_gram_nanograms("-1"), Err(TonAmountError::NotANumber));
        assert_eq!(
            parse_gram_nanograms("1.2.3"),
            Err(TonAmountError::NotANumber)
        );
        assert_eq!(parse_gram_nanograms("1."), Err(TonAmountError::NotANumber));
        assert_eq!(parse_gram_nanograms("abc"), Err(TonAmountError::NotANumber));
        assert_eq!(parse_gram_nanograms("1,5"), Err(TonAmountError::NotANumber));
        // 超过 9 位小数：Gram 最小单位是 10^-9，再细表示不了。
        assert_eq!(
            parse_gram_nanograms("1.0000000001"),
            Err(TonAmountError::TooManyDecimals)
        );
        // 超出 i64 的 nanogram 上界（约 9.22e9 Gram）。
        assert_eq!(
            parse_gram_nanograms("10000000000000000000"),
            Err(TonAmountError::Overflow)
        );
    }

    #[test]
    fn transfer_validation_follows_unigram_order() {
        let gram = 1_000_000_000;
        // 未充值：余额为 0 时先报「先充值」，而不是先报金额问题。
        assert_eq!(
            ton_transfer_block(gram, 0, 0, 0),
            Some(TonTransferBlock::NotFunded)
        );
        // 金额为 0 不算错（另有「请输入有效金额」的提示，语义不同）。
        assert_eq!(ton_transfer_block(0, 0, 10 * gram, 0), None);
        // 低于 TDLib 的最小转账额。
        assert_eq!(
            ton_transfer_block(gram, 2 * gram, 10 * gram, 0),
            Some(TonTransferBlock::BelowMinimum)
        );
        // 超过余额。
        assert_eq!(
            ton_transfer_block(10 * gram, 0, 5 * gram, 0),
            Some(TonTransferBlock::ExceedsBalance)
        );
        // 金额本身没超，但加手续费超了。
        assert_eq!(
            ton_transfer_block(5 * gram, 0, 5 * gram, gram),
            Some(TonTransferBlock::ExceedsBalanceWithFee)
        );
        // 余额充足 + 手续费也够：可以发。
        assert_eq!(ton_transfer_block(5 * gram, gram, 10 * gram, gram), None);
    }

    #[test]
    fn private_chat_user_id_only_reads_personal_chats() {
        let private = json!({
            "@type": "chat",
            "id": 42,
            "type": { "@type": "chatTypePrivate", "user_id": 777i64 }
        });
        assert_eq!(private_chat_user_id(&private), Some(777));

        // 拒绝侧：群 / 频道 / 机器人私聊之外的形态都不能当收款人。
        let group = json!({
            "@type": "chat",
            "id": 1,
            "type": { "@type": "chatTypeBasicGroup", "basic_group_id": 9 }
        });
        assert_eq!(private_chat_user_id(&group), None);
        let missing_type = json!({ "@type": "chat", "id": 1 });
        assert_eq!(private_chat_user_id(&missing_type), None);
        // user_id = 0 表示未知，也不能当收款人。
        let zero = json!({
            "@type": "chat",
            "id": 1,
            "type": { "@type": "chatTypePrivate", "user_id": 0 }
        });
        assert_eq!(private_chat_user_id(&zero), None);
    }

    #[test]
    fn wallet_address_takes_first_non_empty_entry() {
        let value = json!({
            "@type": "userTonWalletAddresses",
            "addresses": [
                { "@type": "userTonWalletAddress", "user_id": 5i64, "wallet_address": "", "public_key": "0" },
                { "@type": "userTonWalletAddress", "user_id": 7i64, "wallet_address": "UQabc", "public_key": "00ff" }
            ]
        });
        let wallet = first_ton_wallet_address(&value).expect("应挑出带地址的那条");
        assert_eq!(wallet.user_id, 7);
        assert_eq!(wallet.address, "UQabc");
        assert!(public_key_present(&wallet.public_key));

        // 拒绝侧：没有条目 / 全是空地址 = 该用户没有钱包。
        assert_eq!(
            first_ton_wallet_address(
                &json!({ "@type": "userTonWalletAddresses", "addresses": [] })
            ),
            None
        );
        assert_eq!(
            first_ton_wallet_address(&json!({
                "@type": "userTonWalletAddresses",
                "addresses": [{ "@type": "userTonWalletAddress", "user_id": 5i64, "wallet_address": "   " }]
            })),
            None
        );
    }

    #[test]
    fn all_zero_public_key_means_absent() {
        // TDLib 没拿到公钥时给的是全 0，不是 null：只有非 0 字节才算「有」。
        assert!(!public_key_present(""));
        assert!(!public_key_present("0000000000"));
        assert!(public_key_present("00010000"));
    }

    #[test]
    fn address_shows_short_but_keeps_full_for_sending() {
        let address = "UQBvH6vZk1l9Kk2mNq7rRt3sXy4zAb5cD6eF7gH8iJ9k";
        let short = short_ton_address(address);
        assert!(short.starts_with("UQBvH6vZ"));
        assert!(short.ends_with("H8iJ9k"));
        assert!(short.contains('…'));
        // 短地址不缩（避免变成 "UQ…bc" 这种看不出东西的串）。
        assert_eq!(short_ton_address("UQabc"), "UQabc");
        // 分组只用于展示：4 个一组，拼回去必须还是完整地址。
        let groups = ton_address_groups(address);
        assert!(groups.iter().all(|group| group.chars().count() <= 4));
        assert_eq!(groups.concat(), address);
    }
}

pub fn formatted_text(value: Option<&Value>) -> String {
    match value {
        Some(value) => value
            .get("text")
            .and_then(Value::as_str)
            .or_else(|| value.as_str())
            .unwrap_or_default()
            .to_owned(),
        None => String::new(),
    }
}
