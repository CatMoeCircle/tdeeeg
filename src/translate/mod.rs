//! 本地翻译基础设施：目标语言映射 + 语言识别 /「是否应该翻译」门控。
//!
//! - 目标语言映射：设置页存的是「0 = 跟随语言包，1..=12 = `NetExtra::target_langs()` 下标 + 1」，
//!   发 `translateMessageText` / `translateText` 之前必须换成 TDLib 的 IETF 语言码；
//!   这里是唯一一份映射，设置页的 13 项下标与 `TARGET_LANGS` 一一对应。
//! - 门控规则见 `lang_detect` 模块。

pub mod lang_detect;
pub mod web;

/// 设置里 `NetExtra::provider_message` / `provider_chat` 的提供方取值。
/// 0 默认 Telegram、1 Google、2 微软 Bing、3 AI（历史值保持不变）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    Telegram,
    Google,
    Bing,
    Ai,
}

impl Provider {
    /// 设置值 → 提供方；未知 / 脏值回落 Telegram（与旧行为一致）。
    pub fn from_setting(value: usize) -> Self {
        match value {
            1 => Self::Google,
            2 => Self::Bing,
            3 => Self::Ai,
            _ => Self::Telegram,
        }
    }

    /// 提供方 → 设置值。
    pub fn setting_value(self) -> usize {
        match self {
            Self::Telegram => 0,
            Self::Google => 1,
            Self::Bing => 2,
            Self::Ai => 3,
        }
    }
}

/// `translateText.to_language_code` 的目标语言（顺序与 `NetExtra::target_langs()` 一致）。
///
/// 是 100+ 项全表（`TRANSLATE_TARGET_LANGUAGES`），原生版设置页只暴露前 12 项
/// （`src/ui/pages/settings_net/translate.rs` 与 `common::target_lang_code` 同序）。
pub const TARGET_LANGS: [(&str, &str); 12] = [
    ("简体中文", "zh-CN"),
    ("繁體中文", "zh-TW"),
    ("English", "en"),
    ("日本語", "ja"),
    ("Русский", "ru"),
    ("Español", "es"),
    ("Deutsch", "de"),
    ("Français", "fr"),
    ("한국어", "ko"),
    ("Italiano", "it"),
    ("Português", "pt"),
    ("العربية", "ar"),
];

/// 设置里的目标语言数（含「跟随语言包」）。
pub const TARGET_OPTIONS: usize = TARGET_LANGS.len() + 1;

/// 界面语言下标 → TDLib 语言码（`settings::LANGUAGES` 同序）。
pub fn ui_language_code(index: usize) -> &'static str {
    crate::settings::LANGUAGES
        .get(index)
        .map(|(_, code)| *code)
        .unwrap_or("zh-CN")
}

/// 界面语言下标 → 语言显示名。
pub fn ui_language_label(index: usize) -> &'static str {
    crate::settings::LANGUAGES
        .get(index)
        .map(|(name, _)| *name)
        .unwrap_or("简体中文")
}

/// 目标语言下标 → TDLib 语言码。`target == 0` 表示跟随界面语言包。
pub fn target_code(target: usize, ui_language_index: usize) -> &'static str {
    if target == 0 {
        return ui_language_code(ui_language_index);
    }
    TARGET_LANGS
        .get(target - 1)
        .map(|(_, code)| *code)
        .unwrap_or("zh-CN")
}

/// 下拉 / 菜单用的选项数（含「跟随语言包」）。
pub fn option_count() -> usize {
    TARGET_OPTIONS
}

/// 下拉 / 菜单用的显示名列表：第 0 项 = 跟随语言包，1..=12 = [TARGET_LANGS] 的语言名。
///
/// 设置页「翻译为」、翻译弹窗目标语言下拉、会话翻译栏语言菜单都读这一份，
/// 保证「菜单下标 == `settings.translate.target`」的语义只有一种。
pub fn option_labels() -> Vec<String> {
    let mut labels = Vec::with_capacity(TARGET_OPTIONS);
    labels.push(crate::i18n::tr_owned("own.common.follow_language_pack"));
    labels.extend(TARGET_LANGS.iter().map(|(label, _)| (*label).to_string()));
    labels
}

/// 目标语言下标 → 显示名。`target == 0` 时显示当前语言包的语言名。
pub fn target_label(target: usize, ui_language_index: usize) -> &'static str {
    if target == 0 {
        return ui_language_label(ui_language_index);
    }
    TARGET_LANGS
        .get(target - 1)
        .map(|(name, _)| *name)
        .unwrap_or("简体中文")
}

/// 空译文的语义：Telegram 对「原文已经是目标语言」的消息会返回空字符串，那不算失败。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmptyTranslation {
    /// 原文语言 == 目标语言：无需翻译。
    AlreadyTargetLanguage,
    /// 其它情况：真的失败（模型不可用 / 服务端异常）。
    Failed,
}

/// 空译文分类：复用本地语言识别（`lang_detect::decide_should_translate`）判断
/// 「原文是否已经是目标语言」；识别器不可用或语言不同都按失败处理。
pub fn classify_empty_translation(source_text: &str, target_code: &str) -> EmptyTranslation {
    let reason = lang_detect::decide_should_translate(source_text, target_code, &[], Some(0.5))
        .map(|decision| decision.reason)
        .ok();
    classify_empty_reason(reason.as_deref())
}

/// 纯函数：门控 `reason` → 空译文语义（`same_as_target` = 无需翻译）。单测直接覆盖。
fn classify_empty_reason(reason: Option<&str>) -> EmptyTranslation {
    match reason {
        Some("same_as_target") => EmptyTranslation::AlreadyTargetLanguage,
        _ => EmptyTranslation::Failed,
    }
}

/// 「该消息已经是目标语言，无需翻译」的界面文案。
///
/// 没有对应 key（它没有「空译文」这一态，`Resources.xml` 里只有
/// `TranslationFailedAlert1/2`），保留自有中文。
pub fn already_target_text() -> String {
    crate::i18n::tr_owned("own.ui.this_message_is_already_in_the_target_language_no_translation_is")
}
