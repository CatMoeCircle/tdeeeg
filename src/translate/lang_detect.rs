//! 本地语言识别：语言识别 + 翻译门控。
//!
//! 模型与运行时：
//! - `crates/langdetect`：MediaPipe LangID TFLite 模型 + edgefirst-tflite
//!   （许可见 THIRD_PARTY.md），Windows 的动态库在 `crates/langdetect/vendor/tensorflowlite_c.dll`；
//!
//! 前端（egui）直接同步调用；模型单次推理在毫秒级，只在开发者选项/翻译门控里触发。

use std::sync::{Mutex, OnceLock};

use langdetect::Detector;

/// 单条识别结果：语言代码 + 置信度。
#[derive(Debug, Clone, Default)]
pub struct LanguageDetection {
    /// BCP-47 风格语言码（模型 labels），如 `en` / `zh` / `fr`
    pub language: String,
    /// Softmax 置信度，`[0, 1]`
    pub confidence: f32,
}

/// `Detector` 含 TFLite 裸指针，本身不是 `Send`。识别经全局互斥串行访问，
/// 这里只声明可在线程间移动所有权。
struct SendDetector(Detector);

unsafe impl Send for SendDetector {}

static DETECTOR: OnceLock<Mutex<Option<SendDetector>>> = OnceLock::new();

fn detector() -> Result<std::sync::MutexGuard<'static, Option<SendDetector>>, String> {
    let cell = DETECTOR.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().map_err(|e| e.to_string())?;
    if guard.is_none() {
        let model = crate::assets::bytes("assets/langdetect/language_detector.tflite");
        let det = Detector::from_model_bytes(model.to_vec()).map_err(|e| e.to_string())?;
        *guard = Some(SendDetector(det));
    }
    Ok(guard)
}

fn detect_raw(text: &str, top_k: usize) -> Result<Vec<LanguageDetection>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("文本为空".into());
    }
    let guard = detector()?;
    let det = guard.as_ref().ok_or("识别器未初始化")?;
    let all = det.0.detect(trimmed).map_err(|e| e.to_string())?;
    let limit = if top_k == 0 {
        all.len()
    } else {
        top_k.min(all.len())
    };
    Ok(all
        .into_iter()
        .take(limit)
        .map(|d| LanguageDetection {
            language: d.language,
            confidence: d.score,
        })
        .collect())
}

/// 识别文本语言，按置信度降序返回前 `top_k` 个候选（0 = 全部）。
pub fn detect_languages(text: &str, top_k: usize) -> Result<Vec<LanguageDetection>, String> {
    detect_raw(text, top_k)
}

// ==================== 翻译过滤：消息排除 + 目标语言不译 ====================

/// 翻译门控结果（供「全部翻译 / 自动翻译」跳过消息）。
#[derive(Debug, Clone, Default)]
pub struct ShouldTranslateDecision {
    /// 是否应翻译该文本
    pub should_translate: bool,
    /// 识别到的源语言码（未识别时为空串）
    pub detected_language: String,
    /// 识别置信度，`[0, 1]`；未识别为 0
    pub confidence: f32,
    /// `ok` | `empty` | `same_as_target` | `excluded` | `undetected`
    pub reason: String,
}

/// 取语言码主标签：`zh-CN` / `zh-Hans` / `zh_cn` → `zh`
fn base_lang(code: &str) -> &str {
    code.trim().split(['-', '_']).next().unwrap_or(code.trim())
}

/// 语言码是否表示同一语种（精确或主标签相同）。
fn lang_matches(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let al = a.to_ascii_lowercase();
    let bl = b.to_ascii_lowercase();
    if al == bl {
        return true;
    }
    base_lang(&al) == base_lang(&bl)
}

/// 已识别的源语言是否还能参与「全部翻译」。
///
/// 与 [`decide_should_translate`] 高置信度分支的排除规则相同（不是目标语言、不在
/// 不翻译列表），并额外把 `und` 当作不可翻：会话级门控要先「成功识别」才显示翻译栏。
pub fn language_needs_translation(
    language: &str,
    target_lang: &str,
    do_not_translate: &[String],
) -> bool {
    if language.trim().is_empty() || lang_matches(language, "und") {
        return false;
    }
    if lang_matches(language, target_lang) {
        return false;
    }
    !do_not_translate
        .iter()
        .any(|code| lang_matches(code, language))
}

/// 判断文本是否需要翻译（语言检测驱动的消息排除 + 目标语言本身不译）。
///
/// - `do_not_translate`：源语言排除列表（命中则不译）
/// - `target_lang`：目标语言；原文已是该语言时不译
/// - `min_confidence`：低于该置信度视为无法识别（默认 0.5）
pub fn decide_should_translate(
    text: &str,
    target_lang: &str,
    do_not_translate: &[String],
    min_confidence: Option<f32>,
) -> Result<ShouldTranslateDecision, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(ShouldTranslateDecision {
            should_translate: false,
            detected_language: String::new(),
            confidence: 0.0,
            reason: "empty".into(),
        });
    }

    let min_conf = min_confidence.unwrap_or(0.50);
    let top = detect_raw(trimmed, 1)?.into_iter().next();

    let Some(detected) = top else {
        return Ok(ShouldTranslateDecision {
            should_translate: !do_not_translate.iter().any(|c| lang_matches(c, "und")),
            detected_language: String::new(),
            confidence: 0.0,
            reason: "undetected".into(),
        });
    };

    let lang = detected.language.clone();
    let conf = detected.confidence;

    // 低置信度：视为无法识别。排除列表含 und 时跳过，否则仍尝试翻译
    if conf < min_conf {
        let skip = do_not_translate
            .iter()
            .any(|c| lang_matches(c, "und") || lang_matches(c, &lang));
        return Ok(ShouldTranslateDecision {
            should_translate: !skip,
            detected_language: lang,
            confidence: conf,
            reason: if skip {
                "excluded".into()
            } else {
                "undetected".into()
            },
        });
    }

    // 消息排除：源语言命中 do_not_translate
    if do_not_translate.iter().any(|c| lang_matches(c, &lang)) {
        return Ok(ShouldTranslateDecision {
            should_translate: false,
            detected_language: lang,
            confidence: conf,
            reason: "excluded".into(),
        });
    }

    // 不翻译目标语言：原文已是目标语言
    if lang_matches(&lang, target_lang) {
        return Ok(ShouldTranslateDecision {
            should_translate: false,
            detected_language: lang,
            confidence: conf,
            reason: "same_as_target".into(),
        });
    }

    Ok(ShouldTranslateDecision {
        should_translate: true,
        detected_language: lang,
        confidence: conf,
        reason: "ok".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::language_needs_translation;

    fn excluded(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|code| (*code).to_string()).collect()
    }

    #[test]
    fn recognized_language_gate_requires_a_source_language() {
        assert!(!language_needs_translation("", "zh-CN", &[]));
        assert!(!language_needs_translation("und", "zh-CN", &[]));
        assert!(language_needs_translation("en", "zh-CN", &[]));
    }

    #[test]
    fn recognized_language_gate_rejects_target_and_excluded_languages() {
        assert!(!language_needs_translation("zh", "zh-CN", &[]));
        assert!(!language_needs_translation(
            "fr-CA",
            "zh-CN",
            &excluded(&["fr"])
        ));
        assert!(language_needs_translation(
            "de",
            "zh-CN",
            &excluded(&["fr"])
        ));
    }

    #[test]
    fn recognized_language_gate_compares_primary_subtag() {
        assert!(!language_needs_translation("en-US", "en", &[]));
        assert!(!language_needs_translation(
            "pt-BR",
            "zh-CN",
            &excluded(&["pt"])
        ));
        assert!(!language_needs_translation(
            "pt-BR",
            "en",
            &excluded(&["pt"])
        ));
    }
}
