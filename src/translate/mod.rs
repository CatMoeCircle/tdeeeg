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

/// 把语言识别器 / TDLib 的语言码归一成可持久化的主语言标签。
///
/// 识别器会返回 `zh`、`ar-Latn`、`iw` 这类标签，而设置页使用 `zh-CN` / `he`。
/// 统一成小写主标签（并修正常用旧码）后，门控、持久化和撤销才能比较同一份值。
pub fn normalize_language_code(code: &str) -> Option<String> {
    let normalized = code.trim().replace('_', "-").to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    let primary = normalized.split('-').next().unwrap_or_default();
    let primary = match primary {
        "" => return None,
        "zh" => {
            let traditional = normalized
                .split('-')
                .skip(1)
                .any(|part| matches!(part, "hant" | "tw" | "hk" | "mo"));
            return Some(if traditional { "zh-tw" } else { "zh-cn" }.to_string());
        }
        "iw" => "he",
        "in" => "id",
        "ji" => "yi",
        "fil" => "tl",
        other => other,
    };
    Some(primary.to_string())
}

/// 两个语言码是否表示同一语种（忽略地区、大小写与常用旧码）。
pub fn language_codes_match(left: &str, right: &str) -> bool {
    match (
        normalize_language_code(left),
        normalize_language_code(right),
    ) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

/// 翻译页旧版排除下标（`NetExtra::do_not_translate`）与聊天栏持久化语言码合并后的规则。
pub fn excluded_language_codes(legacy_indices: &[usize], extra_codes: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(legacy_indices.len() + extra_codes.len());
    for index in legacy_indices {
        if let Some((_, code)) = TARGET_LANGS.get(*index) {
            push_unique_language_code(&mut out, code);
        }
    }
    for code in extra_codes {
        push_unique_language_code(&mut out, code);
    }
    out
}

/// 该语言是否已在任一份排除规则里。
pub fn language_is_excluded(code: &str, legacy_indices: &[usize], extra_codes: &[String]) -> bool {
    excluded_language_codes(legacy_indices, extra_codes)
        .iter()
        .any(|excluded| language_codes_match(excluded, code))
}

/// 把语言加入排除规则；能在旧 12 项目录中命中的仍写旧下标，其余写语言码。
///
/// 返回 true 表示规则发生了变化。重复添加不会产生重复项。
pub fn add_excluded_language(
    legacy_indices: &mut Vec<usize>,
    extra_codes: &mut Vec<String>,
    code: &str,
) -> bool {
    let Some(normalized) = normalize_language_code(code) else {
        return false;
    };
    if language_is_excluded(&normalized, legacy_indices, extra_codes) {
        return false;
    }
    let exact_index = TARGET_LANGS.iter().position(|(_, target)| {
        normalize_language_code(target).as_deref() == Some(normalized.as_str())
    });
    let matched_index = exact_index.or_else(|| {
        TARGET_LANGS
            .iter()
            .position(|(_, target)| language_codes_match(target, &normalized))
    });
    if let Some(index) = matched_index {
        legacy_indices.push(index);
        legacy_indices.sort_unstable();
        legacy_indices.dedup();
    } else {
        extra_codes.push(normalized);
        extra_codes.sort();
    }
    true
}

/// 从旧下标或扩展语言码里移除一条排除规则；返回是否真的移除。
pub fn remove_excluded_language(
    legacy_indices: &mut Vec<usize>,
    extra_codes: &mut Vec<String>,
    code: &str,
) -> bool {
    let Some(normalized) = normalize_language_code(code) else {
        return false;
    };
    let before = legacy_indices.len();
    legacy_indices.retain(|index| {
        TARGET_LANGS
            .get(*index)
            .is_none_or(|(_, target)| !language_codes_match(target, &normalized))
    });
    let mut changed = legacy_indices.len() != before;
    let before = extra_codes.len();
    extra_codes.retain(|candidate| !language_codes_match(candidate, &normalized));
    changed |= extra_codes.len() != before;
    changed
}

fn push_unique_language_code(out: &mut Vec<String>, code: &str) {
    let Some(normalized) = normalize_language_code(code) else {
        return;
    };
    if !out
        .iter()
        .any(|existing| language_codes_match(existing, &normalized))
    {
        out.push(normalized);
    }
}

/// 语言码的界面展示名：优先设置页已有的语言名，其次语言包官方语言名，最后回退语言码。
pub fn language_display_label(code: &str) -> String {
    let Some(normalized) = normalize_language_code(code) else {
        return String::new();
    };
    if let Some((label, _)) = TARGET_LANGS
        .iter()
        .find(|(_, target)| normalize_language_code(target).as_deref() == Some(normalized.as_str()))
    {
        return (*label).to_string();
    }
    if let Some((label, _)) = TARGET_LANGS
        .iter()
        .find(|(_, target)| language_codes_match(target, &normalized))
    {
        return (*label).to_string();
    }
    const KEYS: [(&str, &str); 34] = [
        ("ar", "TranslateLanguageAR"),
        ("be", "TranslateLanguageBE"),
        ("ca", "TranslateLanguageCA"),
        ("cs", "TranslateLanguageCS"),
        ("de", "TranslateLanguageDE"),
        ("en", "TranslateLanguageEN"),
        ("eo", "TranslateLanguageEO"),
        ("es", "TranslateLanguageES"),
        ("fa", "TranslateLanguageFA"),
        ("fi", "TranslateLanguageFI"),
        ("fr", "TranslateLanguageFR"),
        ("he", "TranslateLanguageHE"),
        ("hr", "TranslateLanguageHR"),
        ("hu", "TranslateLanguageHU"),
        ("id", "TranslateLanguageID"),
        ("it", "TranslateLanguageIT"),
        ("ja", "TranslateLanguageJA"),
        ("ko", "TranslateLanguageKO"),
        ("ml", "TranslateLanguageML"),
        ("ms", "TranslateLanguageMS"),
        ("nl", "TranslateLanguageNL"),
        ("no", "TranslateLanguageNO"),
        ("pl", "TranslateLanguagePO"),
        ("pt", "TranslateLanguagePT"),
        ("ro", "TranslateLanguageRO"),
        ("ru", "TranslateLanguageRU"),
        ("sk", "TranslateLanguageSK"),
        ("sr", "TranslateLanguageSR"),
        ("sv", "TranslateLanguageSV"),
        ("ta", "TranslateLanguageTA"),
        ("tr", "TranslateLanguageTR"),
        ("uk", "TranslateLanguageUK"),
        ("uz", "TranslateLanguageUZ"),
        ("zh", "TranslateLanguageZH"),
    ];
    if let Some((_, key)) = KEYS.iter().find(|(lang, _)| *lang == normalized) {
        if let Some(text) = crate::i18n::lookup_exact(key) {
            return text;
        }
    }
    normalized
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_language_code_folds_regions_and_legacy_aliases() {
        assert_eq!(
            normalize_language_code("zh-Hant-HK").as_deref(),
            Some("zh-tw")
        );
        assert_eq!(
            normalize_language_code("zh_Hans_CN").as_deref(),
            Some("zh-cn")
        );
        assert_eq!(normalize_language_code("iw-IL").as_deref(), Some("he"));
        assert_eq!(normalize_language_code("fil-PH").as_deref(), Some("tl"));
        assert_eq!(normalize_language_code("   "), None);
    }

    #[test]
    fn exclude_rules_cover_legacy_and_arbitrary_language_codes() {
        let mut legacy = vec![2usize];
        let mut extra = Vec::new();
        assert!(add_excluded_language(&mut legacy, &mut extra, "fr-CA"));
        assert!(add_excluded_language(&mut legacy, &mut extra, "fil-PH"));
        assert!(!add_excluded_language(&mut legacy, &mut extra, "fr"));

        assert_eq!(legacy, vec![2, 7]);
        assert_eq!(extra, vec!["tl"]);
        assert!(language_is_excluded("fr", &legacy, &extra));
        assert!(language_is_excluded("tl-PH", &legacy, &extra));
        assert!(!language_is_excluded("de", &legacy, &extra));

        assert!(remove_excluded_language(&mut legacy, &mut extra, "fr-FR"));
        assert!(remove_excluded_language(&mut legacy, &mut extra, "fil"));
        assert!(!language_is_excluded("fr", &legacy, &extra));
        assert!(!language_is_excluded("tl", &legacy, &extra));
    }

    #[test]
    fn merged_exclude_list_has_no_duplicate_languages() {
        let merged = excluded_language_codes(&[1], &["zh-TW".into(), "uk".into(), "UK".into()]);
        assert_eq!(merged, vec!["zh-tw", "uk"]);
    }
}
