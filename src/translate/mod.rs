//! 本地翻译基础设施：目标语言映射 + 语言识别 /「是否应该翻译」门控。
//!
//! - 目标语言映射：设置页存的是「0 = 跟随语言包，1..=12 = `NetExtra::target_langs()` 下标 + 1」，
//!   发 `translateMessageText` / `translateText` 之前必须换成 TDLib 的 IETF 语言码；
//!   这里是唯一一份映射，设置页的 13 项下标与 `TARGET_LANGS` 一一对应。
//! - 门控规则见 `lang_detect` 模块。

pub mod lang_detect;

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
    labels.push(crate::i18n::tr_own("跟随语言包"));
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
    crate::i18n::tr_own("该消息已经是目标语言，无需翻译")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_language_pack_uses_ui_language() {
        // 0 = 跟随语言包：中文界面 → zh-CN，英文界面 → en，日文界面 → ja。
        assert_eq!(target_code(0, 0), "zh-CN");
        assert_eq!(target_code(0, 2), "en");
        assert_eq!(target_code(0, 7), "ja");
        // 越界下标回退 zh-CN，不能 panic。
        assert_eq!(target_code(0, 99), "zh-CN");
        assert_eq!(target_label(0, 99), "简体中文");
    }

    #[test]
    fn explicit_target_matches_settings_page_index() {
        // 设置页下标 1..=12 与 NetExtra::target_langs() 一一对应。
        assert_eq!(target_code(1, 0), "zh-CN");
        assert_eq!(target_code(2, 0), "zh-TW");
        assert_eq!(target_code(3, 0), "en");
        assert_eq!(target_code(4, 0), "ja");
        assert_eq!(target_code(12, 0), "ar");
        assert_eq!(target_label(3, 0), "English");
    }

    #[test]
    fn option_labels_align_with_settings_directory() {
        // 语言菜单 / 设置页下拉共用这一份：第 0 项跟随语言包，1..=12 是语言。
        let labels = option_labels();
        assert_eq!(labels.len(), option_count());
        assert_eq!(
            labels.len(),
            crate::settings::net::NetExtra::target_langs().len() + 1
        );
        assert_eq!(labels[0], crate::i18n::tr_own("跟随语言包"));
        for (index, (label, code)) in TARGET_LANGS.iter().enumerate() {
            let option = index + 1;
            assert_eq!(labels[option], *label);
            // 会话翻译栏菜单下标 == 设置页下标：两边算出同一个语言码。
            let settings = crate::settings::TranslateSettings {
                target: option,
                ..Default::default()
            };
            assert_eq!(settings.target_code(0), *code);
            assert_eq!(target_code(option, 0), *code);
        }
    }

    #[test]
    fn empty_translation_semantics() {
        // 识别器判定「原文已是目标语言」→ 无需翻译（不是错误）。
        assert_eq!(
            classify_empty_reason(Some("same_as_target")),
            EmptyTranslation::AlreadyTargetLanguage
        );
        // 其它门控原因、空文本、识别器不可用（None）都按真失败处理。
        for reason in ["ok", "empty", "excluded", "undetected", ""] {
            assert_eq!(
                classify_empty_reason(Some(reason)),
                EmptyTranslation::Failed
            );
        }
        assert_eq!(classify_empty_reason(None), EmptyTranslation::Failed);
        assert!(!already_target_text().trim().is_empty());
    }

    #[test]
    fn out_of_range_target_falls_back_to_zh_cn() {
        assert_eq!(target_code(99, 0), "zh-CN");
        assert_eq!(target_label(99, 0), "简体中文");
    }

    #[test]
    fn target_lang_codes_are_unique_and_ordered_like_settings() {
        // 与 NetExtra::target_langs() 顺序必须一致，否则设置页下拉选的语言和请求不一致。
        let settings_labels = crate::settings::net::NetExtra::target_langs();
        assert_eq!(settings_labels.len(), TARGET_LANGS.len());
        for (index, (label, _)) in TARGET_LANGS.iter().enumerate() {
            assert_eq!(settings_labels[index], *label);
        }
        let mut codes: Vec<&str> = TARGET_LANGS.iter().map(|(_, code)| *code).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), TARGET_LANGS.len());
    }
}
