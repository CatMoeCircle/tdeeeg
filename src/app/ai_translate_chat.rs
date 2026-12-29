//! 「全部翻译」运行时：按语言门控收集消息、排队翻译（TDLib 官方或 AI 供应商）。
//!
//! 译文写进 chat_actions.translated（与右键翻译共用显示层），并打上 translated_auto 标记；
//! 关闭全部翻译时只清掉自动产生的这一批，手动翻译保留。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::mpsc::TryRecvError;

use eframe::egui;

use crate::store::models::{ChatItem, ChatKind, MessageView};

use super::ai_runtime::ChatLanguageProbe;
use super::App;

/// 源语言统计最多取多少字节的非本人正文（识别不出时可由旧页加载补样本）。
const CHAT_LANGUAGE_SAMPLE_BYTES: usize = 8_000;
/// 与单条消息门控相同的语言识别置信度阈值。
const CHAT_LANGUAGE_MIN_CONFIDENCE: f32 = 0.5;

impl App {
    /// 用户对「全部翻译」的原始开关（持久化）；是否真正生效还要过 `CanTranslate`。
    fn chat_translate_requested(&self, chat_id: i64) -> bool {
        self.settings
            .translate
            .chat_translating
            .get(&chat_id)
            .copied()
            .unwrap_or(false)
    }

    /// 全部翻译是否生效：用户已打开，并且聊天级 `CanTranslate` 门控通过。
    pub(crate) fn chat_translate_enabled(&self, chat_id: i64) -> bool {
        self.chat_translate_requested(chat_id) && self.chat_translate_can_translate(chat_id)
    }

    /// 聊天级门控：聊天可翻译、所选翻译提供方就绪、已成功识别源语言，
    /// 且源语言不在目标语言 / 「不翻译」列表里；尚未识别时返回 false。
    pub(crate) fn chat_translate_can_translate(&self, chat_id: i64) -> bool {
        // 「全部翻译」只支持消息内（mode 1）与原位替换（mode 2）；弹窗模式（mode 0）不显示翻译栏、
        // 也不自动翻译任何消息。
        if !chat_translate_mode_supported(self.settings.translate.mode) {
            return false;
        }
        #[cfg(debug_assertions)]
        if std::env::var_os("TD_TRANSLATE_BAR").is_some() {
            return true;
        }
        let Some(chat) = self.chats.get(chat_id) else {
            return false;
        };
        let detected = self
            .ai
            .chat_language
            .get(&chat_id)
            .and_then(|probe| probe.language.as_deref());
        let target = translate_target_code(&self.settings);
        let excluded = self.translate_excluded_codes();
        chat_translate_gate(
            chat,
            self.chat_translate_provider_ready(),
            detected,
            target,
            &excluded,
        )
    }

    /// 官方 / Google / Bing 网页接口无需配置，默认可用；选了 AI 时至少要有已配 Key 且有模型的供应商。
    fn chat_translate_provider_ready(&self) -> bool {
        match crate::translate::Provider::from_setting(self.settings.net_extra.provider_chat) {
            crate::translate::Provider::Telegram
            | crate::translate::Provider::Google
            | crate::translate::Provider::Bing => true,
            crate::translate::Provider::Ai => self
                .settings
                .ai_extra
                .providers
                .iter()
                .any(|provider| provider.has_key() && !provider.models.is_empty()),
        }
    }

    /// 翻译栏是否显示：未手动隐藏，且聊天级语言门控通过。
    pub(crate) fn chat_translate_bar_visible(&self, chat_id: i64) -> bool {
        if self
            .settings
            .translate
            .chat_bar_hidden
            .get(&chat_id)
            .copied()
            .unwrap_or(false)
        {
            return false;
        }
        self.chat_translate_can_translate(chat_id)
    }

    /// 每帧在自动翻译前探测当前会话的源语言；成功识别后不再重跑，识别不出时
    /// 只有样本变化（加载到更多消息）才重试。
    fn probe_selected_chat_language(&mut self, chat_id: i64) {
        if self
            .ai
            .chat_language
            .get(&chat_id)
            .is_some_and(|probe| probe.language.is_some())
        {
            return;
        }
        let Some(chat) = self.chats.get(chat_id) else {
            return;
        };
        let structurally_translatable = !matches!(chat.kind, ChatKind::Secret | ChatKind::Saved)
            && chat.is_translatable
            && self.chat_translate_provider_ready();
        if !structurally_translatable {
            return;
        }
        let Some(sample) = self.chat_language_sample() else {
            return;
        };
        let mut hasher = DefaultHasher::new();
        sample.hash(&mut hasher);
        let sample_key = hasher.finish();
        if self
            .ai
            .chat_language
            .get(&chat_id)
            .is_some_and(|probe| probe.sample == sample_key)
        {
            return;
        }
        let language = crate::translate::lang_detect::detect_languages(&sample, 1)
            .ok()
            .and_then(|mut candidates| candidates.drain(..).next())
            .filter(|detected| detected.confidence >= CHAT_LANGUAGE_MIN_CONFIDENCE)
            .map(|detected| detected.language);
        self.ai.chat_language.insert(
            chat_id,
            ChatLanguageProbe {
                sample: sample_key,
                language,
            },
        );
    }

    /// 语言统计样本：最新的一批非本人消息正文（最多约 8KB）；文本为空的跳过。
    /// 限制长度只影响可用样本量，不改变门控口径。
    fn chat_language_sample(&self) -> Option<String> {
        let mut sample = String::new();
        for message in self.messages.iter().rev() {
            if message.outgoing {
                continue;
            }
            let Some(text) = message_translation_text(message) else {
                continue;
            };
            if !sample.is_empty() {
                sample.push('\n');
            }
            sample.push_str(text);
            if sample.len() >= CHAT_LANGUAGE_SAMPLE_BYTES {
                break;
            }
        }
        (!sample.is_empty()).then_some(sample)
    }

    pub(crate) fn chat_translate_set_on(&mut self, chat_id: i64, on: bool) {
        self.settings.translate.chat_translating.insert(chat_id, on);
        self.settings
            .translate
            .chat_bar_hidden
            .insert(chat_id, false);
        if on {
            self.ai.auto_tr_queue.clear();
            self.ai.auto_tr_pending.clear();
            self.ai.auto_gate_cache.clear();
        } else {
            self.ai_clear_auto_translations(chat_id);
        }
    }

    pub(crate) fn chat_translate_hide(&mut self, chat_id: i64) {
        self.settings
            .translate
            .chat_bar_hidden
            .insert(chat_id, true);
        self.settings
            .translate
            .chat_translating
            .insert(chat_id, false);
        self.ai_clear_auto_translations(chat_id);
        self.ai.chat_translate_menu_open = None;
        crate::ui::components::toast::info("已隐藏翻译栏，可在设置 → 翻译里恢复");
    }

    /// 聊天翻译栏「不再翻译」：把当前会话识别出的源语言持久化到排除规则，
    /// 清掉语言门控缓存和自动译文；正在全部翻译时门控会立即关闭，重开后再按新规则扫描。
    pub(crate) fn chat_translate_exclude_detected(&mut self, chat_id: i64) {
        self.ai.chat_translate_menu_open = None;
        let Some(language) = self
            .ai
            .chat_language
            .get(&chat_id)
            .and_then(|probe| probe.language.clone())
        else {
            crate::ui::components::toast::warning("own.common.couldn_t_detect_the_source_language");
            return;
        };
        let mut legacy = self.settings.net_extra.do_not_translate.clone();
        let mut extra = self.settings.translate.do_not_translate_codes.clone();
        let changed = crate::translate::add_excluded_language(&mut legacy, &mut extra, &language);
        self.settings.net_extra.do_not_translate = legacy;
        self.settings.translate.do_not_translate_codes = extra;
        self.ai.auto_gate_cache.clear();
        self.ai_clear_auto_translations(chat_id);
        if changed {
            let label = crate::translate::language_display_label(&language);
            let text = crate::i18n::tr_key_fmt("AddedToDoNotTranslate", &[("0", &label)])
                .replace("**", "");
            crate::ui::components::toast::success(text);
        } else {
            crate::ui::components::toast::info(
                "own.common.language_is_already_in_the_do_not_translate_list",
            );
        }
    }

    /// 设置页移除排除语言后，立即让旧的语言门控缓存与当前会话自动译文失效。
    pub(crate) fn translate_exclusions_changed(&mut self) {
        self.ai.auto_gate_cache.clear();
        if let Some(chat_id) = self.selected_chat {
            self.ai_clear_auto_translations(chat_id);
        }
    }

    pub(crate) fn ai_clear_auto_translations(&mut self, chat_id: i64) {
        let keys: Vec<(i64, i64)> = self
            .chat_actions
            .translated_auto
            .iter()
            .filter(|(cid, _)| *cid == chat_id)
            .copied()
            .collect();
        for key in keys {
            self.chat_actions.remove_translation(key.0, key.1);
            self.chat_actions.translated_auto.remove(&key);
        }
        self.ai.auto_tr_queue.retain(|(cid, _, _)| *cid != chat_id);
        self.ai.auto_tr_pending.retain(|(cid, _)| *cid != chat_id);
    }

    pub(crate) fn ai_auto_translate_set(
        &mut self,
        chat_id: i64,
        message_id: i64,
        text: String,
        provider: crate::translate::Provider,
    ) {
        self.ai.auto_tr_pending.remove(&(chat_id, message_id));
        if text.trim().is_empty() {
            return;
        }
        self.chat_actions
            .set_translation(chat_id, message_id, text, provider);
        self.chat_actions
            .translated_auto
            .insert((chat_id, message_id));
    }

    pub(crate) fn ai_auto_translate_failed(&mut self, extra: &str) {
        if let Some(rest) = extra.strip_prefix("p0_translate_auto:") {
            let mut parts = rest.split(':');
            let chat_id = parts.next().and_then(|value| value.parse::<i64>().ok());
            let message_id = parts.next().and_then(|value| value.parse::<i64>().ok());
            if let (Some(chat_id), Some(message_id)) = (chat_id, message_id) {
                self.ai.auto_tr_pending.remove(&(chat_id, message_id));
            }
        }
    }

    /// 每帧：收集当前会话需要翻译的消息（语言门控后排队），逐个翻译。
    pub(crate) fn ai_auto_translate_tick(&mut self, ctx: &egui::Context) {
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        // 语言探测要先于门控：翻译栏是否显示也必须等这一步给出源语言。
        self.probe_selected_chat_language(chat_id);
        if !self.chat_translate_enabled(chat_id) {
            return;
        }
        let now = ctx.input(|input| input.time);
        let target = translate_target_code(&self.settings);
        if self.ai.auto_tr_rx.is_some() {
            return;
        }
        let mut added = 0usize;
        if self.ai.auto_tr_queue.len() < 32 {
            let mut candidates: Vec<(i64, String)> = Vec::new();
            for message in &self.messages {
                if added >= 4 || self.ai.auto_tr_queue.len() >= 32 {
                    break;
                }
                if message.outgoing || message.album_id != 0 {
                    continue;
                }
                let Some(text) = message_translation_text(message) else {
                    continue;
                };
                let key = (chat_id, message.id);
                if self.chat_actions.translated.contains_key(&key)
                    || self.ai.auto_tr_pending.contains(&key)
                    || self
                        .ai
                        .auto_tr_queue
                        .iter()
                        .any(|(cid, mid, _)| *cid == chat_id && *mid == message.id)
                {
                    continue;
                }
                candidates.push((message.id, text.to_string()));
                added += 1;
            }
            for (message_id, text) in candidates {
                let cache_key = format!("{target}\u{1f}{text}");
                let should = match self.ai.auto_gate_cache.get(&cache_key) {
                    Some(value) => *value,
                    None => {
                        let excluded = self.translate_excluded_codes();
                        let decision = crate::translate::lang_detect::decide_should_translate(
                            &text,
                            target,
                            &excluded,
                            Some(0.5),
                        )
                        .map(|decision| decision.should_translate)
                        .unwrap_or(true);
                        if self.ai.auto_gate_cache.len() > 512 {
                            self.ai.auto_gate_cache.clear();
                        }
                        self.ai.auto_gate_cache.insert(cache_key, decision);
                        decision
                    }
                };
                if should {
                    self.ai.auto_tr_queue.push((chat_id, message_id, text));
                }
            }
        }
        if self.ai.auto_tr_last + 0.12 > now {
            return;
        }
        let Some((chat_id, message_id, text)) = self.ai.auto_tr_queue.first().cloned() else {
            return;
        };
        self.ai.auto_tr_queue.remove(0);
        self.ai.auto_tr_pending.insert((chat_id, message_id));
        self.ai.auto_tr_last = now;
        match crate::translate::Provider::from_setting(self.settings.net_extra.provider_chat) {
            crate::translate::Provider::Telegram => {
                let extra = format!("p0_translate_auto:{chat_id}:{message_id}");
                let _ = self.queue.push(
                    extra,
                    crate::tdlib::queue::Priority::High,
                    crate::tdlib::api::td_api::translate_message_text(
                        chat_id,
                        message_id,
                        target.to_string(),
                        String::new(),
                    ),
                );
            }
            crate::translate::Provider::Google | crate::translate::Provider::Bing => {
                let provider =
                    crate::translate::Provider::from_setting(self.settings.net_extra.provider_chat);
                let (tx, rx) = std::sync::mpsc::channel();
                let spawn = std::thread::Builder::new()
                    .name("web-auto-translate".to_string())
                    .spawn(move || {
                        let result = crate::translate::web::translate(provider, &text, target);
                        let _ = tx.send((chat_id, message_id, provider, result));
                    });
                match spawn {
                    Ok(_) => self.ai.auto_tr_rx = Some(rx),
                    Err(error) => {
                        self.ai.auto_tr_pending.remove(&(chat_id, message_id));
                        eprintln!("[translate] auto web thread failed: {error}");
                        crate::ui::components::toast::error(crate::i18n::tr(
                            "TranslationFailedAlert2",
                            "翻译失败，请稍后重试",
                        ));
                    }
                }
            }
            crate::translate::Provider::Ai => {
                let Some((provider_entry, model_entry)) = crate::settings::ai::translate_provider(
                    &self.settings.ai_extra.providers,
                    self.settings.net_extra.ai_provider,
                    self.settings.net_extra.ai_model,
                ) else {
                    self.ai.auto_tr_pending.remove(&(chat_id, message_id));
                    let detail = "未配置 AI 翻译供应商：请先在设置 → AI 里添加供应商和 API Key";
                    eprintln!("[translate] auto ai provider missing: {detail}");
                    crate::ui::components::toast::error(detail);
                    return;
                };
                let endpoint = provider_entry
                    .endpoint
                    .trim()
                    .trim_end_matches('/')
                    .to_string();
                let api_key = provider_entry.api_key.clone();
                let format = crate::ai::protocol::Format::of_index(provider_entry.format);
                let model = model_entry.id.clone();
                let headers = provider_entry.headers.clone();
                let (tx, rx) = std::sync::mpsc::channel();
                let spawn = std::thread::Builder::new()
                    .name("ai-auto-translate".to_string())
                    .spawn(move || {
                        let headers =
                            crate::ai::protocol::parse_custom_headers(&headers)
                                .unwrap_or_default();
                        let messages = vec![
                            crate::ai::protocol::ChatMessage {
                                role: "system".into(),
                                text: "You are a professional translation engine. Translate the user's text into the target language. Preserve line breaks, punctuation, numbers and formatting. Output ONLY the translated text - no explanations, no quotes, no prefixes.".to_string(),
                                ..Default::default()
                            },
                            crate::ai::protocol::ChatMessage {
                                role: "user".into(),
                                text: format!("Target language: {target}\n\n{text}"),
                                ..Default::default()
                            },
                        ];
                        let client = crate::ai::protocol::ChatClient {
                            format,
                            endpoint: &endpoint,
                            api_key: &api_key,
                            model: &model,
                            tools: &[],
                            effort: None,
                            max_output_tokens: Some(4096),
                            hosted_web_search: false,
                            headers: &headers,
                        };
                        let result = client.generate(&messages).map(|reply| reply.text.trim().to_string());
                        let _ = tx.send((
                            chat_id,
                            message_id,
                            crate::translate::Provider::Ai,
                            result,
                        ));
                    });
                match spawn {
                    Ok(_) => self.ai.auto_tr_rx = Some(rx),
                    Err(error) => {
                        self.ai.auto_tr_pending.remove(&(chat_id, message_id));
                        eprintln!("[translate] auto ai thread failed: {error}");
                        crate::ui::components::toast::error(crate::i18n::tr(
                            "TranslationFailedAlert2",
                            "翻译失败，请稍后重试",
                        ));
                    }
                }
            }
        }
    }

    /// 收 AI 自动翻译回包（由 pump_ai 调用）。
    pub(crate) fn ai_auto_translate_poll(&mut self) {
        let Some(rx) = &self.ai.auto_tr_rx else {
            return;
        };
        match rx.try_recv() {
            Ok((chat_id, message_id, provider, Ok(text))) => {
                self.ai.auto_tr_rx = None;
                self.ai_auto_translate_set(chat_id, message_id, text, provider);
            }
            Ok((_, message_id, _, Err(error))) => {
                self.ai.auto_tr_rx = None;
                // 保留 pending，避免每 120ms 重新入队造成失败风暴；错误可见（日志 + toast）。
                eprintln!("[translate] auto message {message_id} failed: {error}");
                crate::ui::components::toast::error(crate::i18n::tr(
                    "TranslationFailedAlert2",
                    "翻译失败，请稍后重试",
                ));
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.ai.auto_tr_rx = None,
        }
    }
}

/// 会话级显示门控（纯函数，便于单测）：非秘密 / 收藏、`chat.is_translatable`、
/// 提供方可用、已成功识别且语言允许。
fn chat_translate_mode_supported(mode: usize) -> bool {
    matches!(mode.min(2), 1 | 2)
}

fn chat_translate_gate(
    chat: &ChatItem,
    provider_ready: bool,
    detected_language: Option<&str>,
    target_lang: &str,
    excluded: &[String],
) -> bool {
    if matches!(chat.kind, ChatKind::Secret | ChatKind::Saved)
        || !chat.is_translatable
        || !provider_ready
    {
        return false;
    }
    detected_language.is_some_and(|language| {
        crate::translate::lang_detect::language_needs_translation(language, target_lang, excluded)
    })
}

/// 消息用于翻译 / 语言统计的正文：优先内容纯文本（含 caption），否则 `MessageView.text`。
fn message_translation_text(message: &MessageView) -> Option<&str> {
    let plain = message.content.plain_text().trim();
    let text = if plain.is_empty() {
        message.text.trim()
    } else {
        plain
    };
    (!text.is_empty()).then_some(text)
}

pub(crate) fn translate_target_code(settings: &crate::settings::Settings) -> &'static str {
    // 与设置页同一个目录（0 = 跟随语言包，1..=12 = NetExtra::target_langs 下标 + 1）。
    crate::translate::target_code(settings.translate.target, settings.language.index)
}

impl App {
    /// 翻译页旧下标与聊天栏新增语言码合并后的统一排除列表。
    pub(crate) fn translate_excluded_codes(&self) -> Vec<String> {
        crate::translate::excluded_language_codes(
            &self.settings.net_extra.do_not_translate,
            &self.settings.translate.do_not_translate_codes,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{chat_translate_gate, chat_translate_mode_supported};
    use crate::store::models::{ChatItem, ChatKind};

    fn translatable_chat() -> ChatItem {
        ChatItem {
            is_translatable: true,
            ..Default::default()
        }
    }

    #[test]
    fn translate_button_gate_requires_a_detectable_foreign_language() {
        let chat = translatable_chat();
        assert!(chat_translate_gate(&chat, true, Some("en"), "zh-CN", &[]));
        assert!(!chat_translate_gate(&chat, true, None, "zh-CN", &[]));
        assert!(!chat_translate_gate(
            &chat,
            true,
            Some("zh-CN"),
            "zh-CN",
            &[]
        ));
        assert!(!chat_translate_gate(
            &chat,
            true,
            Some("en"),
            "zh-CN",
            &["en".to_owned()]
        ));
    }

    #[test]
    fn translate_button_gate_hides_untranslatable_or_unsupported_chats() {
        let mut chat = translatable_chat();
        assert!(!chat_translate_gate(&chat, false, Some("en"), "zh-CN", &[]));
        chat.is_translatable = false;
        assert!(!chat_translate_gate(&chat, true, Some("en"), "zh-CN", &[]));
        for kind in [ChatKind::Secret, ChatKind::Saved] {
            let chat = ChatItem {
                kind,
                is_translatable: true,
                ..Default::default()
            };
            assert!(!chat_translate_gate(&chat, true, Some("en"), "zh-CN", &[]));
        }
    }

    #[test]
    fn translate_bar_only_supported_for_inline_modes() {
        assert!(!chat_translate_mode_supported(0));
        assert!(chat_translate_mode_supported(1));
        assert!(chat_translate_mode_supported(2));
    }
}
