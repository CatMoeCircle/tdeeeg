//! TDLib account suggestions for the main chat list.

use serde_json::{json, Value};

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SuggestionKind {
    SetBirthdate,
    SetProfilePhoto,
    SetPassword,
    ExtendPremium { manage_url: String },
    Custom { url: String },
}

impl SuggestionKind {
    pub fn key(&self) -> String {
        match self {
            Self::SetBirthdate => "birthday".to_owned(),
            Self::SetProfilePhoto => "profile_photo".to_owned(),
            Self::SetPassword => "password".to_owned(),
            Self::ExtendPremium { .. } => "extend_premium".to_owned(),
            Self::Custom { url } => format!("custom:{url}"),
        }
    }

    pub fn title_key(&self) -> &'static str {
        match self {
            Self::SetBirthdate => "BirthdaySetupTitle",
            Self::SetProfilePhoto => "HintAddYourPhoto",
            Self::SetPassword => "TwoStepVerificationSetPassword",
            Self::ExtendPremium { .. } => "GraceTitle",
            Self::Custom { .. } => "",
        }
    }

    pub fn subtitle_key(&self) -> &'static str {
        match self {
            Self::SetBirthdate => "BirthdaySetupMessage",
            Self::SetProfilePhoto => "HintAddYourPhotoText",
            Self::ExtendPremium { .. } => "GraceMessage",
            _ => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountSuggestion {
    pub kind: SuggestionKind,
    title: String,
    subtitle: String,
    pub can_hide: bool,
    /// Exact object from TDLib; required by hideSuggestedAction, particularly
    /// for suggestedActionCustom which identifies its item by name and URL.
    raw: Value,
}

impl AccountSuggestion {
    pub fn title(&self) -> String {
        let key = self.kind.title_key();
        if key.is_empty() {
            self.title.clone()
        } else {
            crate::i18n::tr(key, key)
        }
    }

    pub fn subtitle(&self) -> String {
        let key = self.kind.subtitle_key();
        if key.is_empty() {
            self.subtitle.clone()
        } else {
            crate::i18n::tr(key, key)
        }
    }
}

#[derive(Default)]
pub struct AccountSuggestions {
    entries: Vec<AccountSuggestion>,
    hiding: Option<String>,
    hiding_backup: Option<AccountSuggestion>,
}

impl AccountSuggestions {
    pub fn clear(&mut self) {
        self.entries.clear();
        self.hiding = None;
        self.hiding_backup = None;
    }

    pub fn apply_update(&mut self, update: &Value) {
        if let Some(list) = update.get("removed_actions").and_then(Value::as_array) {
            for raw in list {
                let Some(entry) = parse_entry(raw) else {
                    continue;
                };
                let key = entry.kind.key();
                self.entries.retain(|item| item.kind.key() != key);
                if self.hiding.as_deref() == Some(key.as_str()) {
                    self.hiding = None;
                    self.hiding_backup = None;
                }
            }
        }
        if let Some(list) = update.get("added_actions").and_then(Value::as_array) {
            for raw in list {
                let Some(entry) = parse_entry(raw) else {
                    continue;
                };
                let key = entry.kind.key();
                self.entries.retain(|item| item.kind.key() != key);
                if self.hiding.as_deref() == Some(key.as_str()) {
                    self.hiding = None;
                    self.hiding_backup = None;
                }
                self.entries.push(entry);
            }
        }
    }

    pub fn mark_hiding(&mut self, key: &str) {
        self.hiding_backup = self
            .entries
            .iter()
            .find(|item| item.kind.key() == key)
            .cloned();
        self.entries.retain(|item| item.kind.key() != key);
        self.hiding = Some(key.to_owned());
    }

    pub fn commit_hiding(&mut self) {
        self.hiding = None;
        self.hiding_backup = None;
    }

    pub fn cancel_hiding(&mut self) {
        if let Some(previous) = self.hiding_backup.take() {
            self.entries.push(previous);
        }
        self.hiding = None;
    }

    pub fn remove_completed(&mut self, key: &str) {
        self.entries.retain(|item| item.kind.key() != key);
        if self.hiding.as_deref() == Some(key) {
            self.hiding = None;
            self.hiding_backup = None;
        }
    }

    /// Returns one fully supported suggestion in priority order.
    pub fn current(
        &self,
        birthday_missing: bool,
        photo_missing: bool,
    ) -> Option<&AccountSuggestion> {
        const ORDER: [&str; 5] = [
            "extend_premium",
            "custom:",
            "birthday",
            "profile_photo",
            "password",
        ];
        for wanted in ORDER {
            let entry = self.entries.iter().find(|entry| {
                let key = entry.kind.key();
                let matches = if wanted.ends_with(':') {
                    key.starts_with(wanted)
                } else {
                    key == wanted
                };
                matches
                    && match entry.kind {
                        SuggestionKind::SetBirthdate => birthday_missing,
                        SuggestionKind::SetProfilePhoto => photo_missing,
                        _ => true,
                    }
            });
            if entry.is_some() {
                return entry;
            }
        }
        None
    }
}

fn text(value: Option<&Value>) -> String {
    value
        .and_then(|v| v.get("text").and_then(Value::as_str).or_else(|| v.as_str()))
        .unwrap_or_default()
        .to_owned()
}

fn parse_kind(raw: &Value) -> Option<SuggestionKind> {
    let ty = raw.get("@type").and_then(Value::as_str)?;
    Some(match ty {
        "suggestedActionSetBirthdate" => SuggestionKind::SetBirthdate,
        "suggestedActionSetProfilePhoto" => SuggestionKind::SetProfilePhoto,
        "suggestedActionSetPassword" => SuggestionKind::SetPassword,
        "suggestedActionExtendPremium" => SuggestionKind::ExtendPremium {
            manage_url: raw
                .get("manage_premium_subscription_url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        },
        "suggestedActionCustom" => SuggestionKind::Custom {
            url: raw
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        },
        _ => return None,
    })
}

fn parse_entry(raw: &Value) -> Option<AccountSuggestion> {
    let kind = parse_kind(raw)?;
    let title = text(raw.get("title"));
    let subtitle = text(raw.get("description"));
    let can_hide = raw
        .get("can_be_hidden")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    Some(AccountSuggestion {
        kind,
        title,
        subtitle,
        can_hide,
        raw: raw.clone(),
    })
}

pub fn hide_request(suggestion: &AccountSuggestion, extra: &str) -> crate::tdlib::api::TdRequest {
    crate::tdlib::api::TdRequest::from(json!({
        "@type": "hideSuggestedAction",
        "action": suggestion.raw,
        "@extra": extra,
    }))
}

impl App {
    pub(crate) fn on_account_suggestions_update(&mut self, update: &Value) {
        self.account_suggestions.apply_update(update);
    }

    pub(crate) fn open_account_suggestion(&mut self, ctx: &egui::Context) {
        let birthday_missing = self.server.profile.birthday.is_none();
        let photo_missing = self.self_photo.is_none();
        let Some(suggestion) = self
            .account_suggestions
            .current(birthday_missing, photo_missing)
            .cloned()
        else {
            return;
        };
        match suggestion.kind {
            SuggestionKind::SetBirthdate => {
                self.route = Route::Settings;
                self.settings_page = SettingsPage::EditProfile;
                self.settings.account_extra.birthday_panel_open = true;
            }
            SuggestionKind::SetProfilePhoto => {
                let purpose = crate::filedlg::PickPurpose::ProfilePhoto;
                match crate::filedlg::FileDialog::new(purpose)
                    .add_filter("Image", &["png", "jpg", "jpeg", "webp"])
                    .pick_file()
                {
                    crate::filedlg::PickFile::Picked(path) => {
                        self.set_profile_photo(&path);
                    }
                    crate::filedlg::PickFile::Cancelled | crate::filedlg::PickFile::Pending => {}
                }
            }
            SuggestionKind::SetPassword => {
                self.route = Route::Settings;
                self.settings_page = SettingsPage::Privacy;
                let extra = &mut self.settings.security_extra;
                extra.two_step_open = true;
                extra.two_step_step = 0;
                extra.two_step_error.clear();
                extra.two_step_current.clear();
                extra.two_step_verified.clear();
                extra.two_step_password.clear();
                extra.two_step_confirm.clear();
                extra.two_step_hint.clear();
                extra.two_step_code.clear();
            }
            SuggestionKind::ExtendPremium { manage_url } => {
                self.open_account_suggestion_url(ctx, &manage_url);
            }
            SuggestionKind::Custom { url } => {
                self.open_account_suggestion_url(ctx, &url);
            }
        }
    }

    fn open_account_suggestion_url(&mut self, ctx: &egui::Context, url: &str) {
        let url = url.trim();
        if url.is_empty() || url.chars().any(char::is_control) {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.couldn_t_open_this_link",
            ));
            return;
        }
        self.open_link(ctx, url);
    }

    pub(crate) fn hide_account_suggestion(&mut self) {
        let birthday_missing = self.server.profile.birthday.is_none();
        let photo_missing = self.self_photo.is_none();
        let Some(suggestion) = self
            .account_suggestions
            .current(birthday_missing, photo_missing)
            .cloned()
        else {
            return;
        };
        if !suggestion.can_hide {
            return;
        }
        self.account_suggestion_seq += 1;
        let extra = format!(
            "account_suggestion:hide:{}:{}",
            self.account_suggestion_seq,
            suggestion.kind.key()
        );
        let request = hide_request(&suggestion, &extra);
        let key = extra.clone();
        if self.queue.push(key.clone(), Priority::High, request) {
            self.account_suggestions.mark_hiding(&suggestion.kind.key());
        } else {
            eprintln!("[suggestions] hide request could not be queued: {key}");
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.the_request_queue_is_busy_please_try_again_later",
            ));
        }
    }

    pub(crate) fn on_account_suggestion_response(
        &mut self,
        kind: &str,
        extra: &str,
        update: &Value,
    ) -> bool {
        if !extra.starts_with("account_suggestion:") {
            return false;
        }
        if kind == "ok" {
            self.account_suggestions.commit_hiding();
            return true;
        }
        if kind == "error" {
            self.account_suggestions.cancel_hiding();
            let message = update
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            eprintln!("[suggestions] hide failed extra={extra}: {message}");
            crate::ui::components::toast::error(crate::i18n::tr_named(
                "own.settings.couldn_t_change_settings_message",
                &[("message", message)],
            ));
            return true;
        }
        true
    }

    pub(crate) fn fail_account_suggestion_hide(&mut self, extra: &str, message: &str) {
        if !extra.starts_with("account_suggestion:") {
            return;
        }
        self.account_suggestions.cancel_hiding();
        eprintln!("[suggestions] hide failed extra={extra}: {message}");
        crate::ui::components::toast::error(crate::i18n::tr_named(
            "own.settings.couldn_t_change_settings_message",
            &[("message", message)],
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_add_and_remove_round_trip() {
        let mut suggestions = AccountSuggestions::default();
        suggestions.apply_update(&json!({
            "removed_actions": [],
            "added_actions": [{"@type": "suggestedActionSetBirthdate"}],
        }));
        assert!(suggestions.current(true, true).is_some());
        suggestions.apply_update(&json!({
            "removed_actions": [{"@type": "suggestedActionSetBirthdate"}],
            "added_actions": [],
        }));
        assert!(suggestions.current(true, true).is_none());
    }

    #[test]
    fn incomplete_actions_are_not_shown() {
        let mut suggestions = AccountSuggestions::default();
        suggestions.apply_update(&json!({
            "removed_actions": [],
            "added_actions": [
                {"@type": "suggestedActionSetLoginEmailAddress", "can_be_hidden": true},
                {"@type": "suggestedActionSetBirthdate"}
            ],
        }));
        assert_eq!(
            suggestions.current(true, true).map(|item| &item.kind),
            Some(&SuggestionKind::SetBirthdate)
        );
        assert!(suggestions.current(false, true).is_none());
    }

    #[test]
    fn custom_suggestion_preserves_server_fields_for_hide() {
        let mut suggestions = AccountSuggestions::default();
        suggestions.apply_update(&json!({
            "removed_actions": [],
            "added_actions": [{
                "@type": "suggestedActionCustom",
                "name": "promo",
                "title": {"text": "Title", "entities": []},
                "description": {"text": "Description", "entities": []},
                "url": "https://example.com"
            }],
        }));
        let item = suggestions.current(true, true).expect("custom");
        assert_eq!(item.title(), "Title");
        assert_eq!(item.subtitle(), "Description");
        let request = hide_request(item, "test");
        assert_eq!(request.name(), "hideSuggestedAction");
        assert_eq!(
            request
                .value()
                .pointer("/action/name")
                .and_then(Value::as_str),
            Some("promo")
        );
    }

    #[test]
    fn failed_hide_restores_the_suggestion() {
        let mut suggestions = AccountSuggestions::default();
        suggestions.apply_update(&json!({
            "removed_actions": [],
            "added_actions": [{"@type": "suggestedActionSetBirthdate"}],
        }));
        suggestions.mark_hiding("birthday");
        assert!(suggestions.current(true, true).is_none());
        suggestions.cancel_hiding();
        assert!(suggestions.current(true, true).is_some());
    }

    #[test]
    fn redelivered_action_replaces_pending_hide() {
        let mut suggestions = AccountSuggestions::default();
        suggestions.apply_update(&json!({
            "removed_actions": [],
            "added_actions": [{"@type": "suggestedActionSetBirthdate"}],
        }));
        suggestions.mark_hiding("birthday");
        suggestions.apply_update(&json!({
            "removed_actions": [],
            "added_actions": [{"@type": "suggestedActionSetBirthdate"}],
        }));
        assert!(suggestions.current(true, true).is_some());
    }

    #[test]
    fn priority_is_stable_and_birthday_requires_missing_value() {
        let mut suggestions = AccountSuggestions::default();
        suggestions.apply_update(&json!({
            "removed_actions": [],
            "added_actions": [
                {"@type": "suggestedActionSetBirthdate"},
                {"@type": "suggestedActionSetProfilePhoto"}
            ],
        }));
        assert_eq!(
            suggestions.current(true, true).map(|item| &item.kind),
            Some(&SuggestionKind::SetBirthdate)
        );
        assert_eq!(
            suggestions.current(false, true).map(|item| &item.kind),
            Some(&SuggestionKind::SetProfilePhoto)
        );
    }
}
