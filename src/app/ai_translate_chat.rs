//! 「全部翻译」运行时：按语言门控收集消息、排队翻译（TDLib 官方或 AI 供应商）。
//!
//! 译文写进 chat_actions.translated（与右键翻译共用显示层），并打上 translated_auto 标记；
//! 关闭全部翻译时只清掉自动产生的这一批，手动翻译保留。

use std::sync::mpsc::TryRecvError;

use eframe::egui;

use crate::store::models::ChatKind;

use super::App;

impl App {
    pub(crate) fn chat_translate_enabled(&self, chat_id: i64) -> bool {
        self.settings
            .translate
            .chat_translating
            .get(&chat_id)
            .copied()
            .unwrap_or(false)
    }

    /// 翻译栏是否显示：已开启全部翻译，或当前会话具备官方 / AI 翻译能力。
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
        #[cfg(debug_assertions)]
        if std::env::var_os("TD_TRANSLATE_BAR").is_some() {
            return true;
        }
        if self.chat_translate_enabled(chat_id) {
            return true;
        }
        let Some(chat) = self.chats.get(chat_id) else {
            return false;
        };
        if matches!(chat.kind, ChatKind::Secret | ChatKind::Saved) {
            return false;
        }
        if self.settings.net_extra.provider_chat == 3 {
            let ready = self
                .settings
                .ai_extra
                .providers
                .iter()
                .any(|provider| provider.has_key() && !provider.models.is_empty());
            if ready {
                return true;
            }
        }
        chat.is_translatable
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

    pub(crate) fn ai_clear_auto_translations(&mut self, chat_id: i64) {
        let keys: Vec<(i64, i64)> = self
            .chat_actions
            .translated_auto
            .iter()
            .filter(|(cid, _)| *cid == chat_id)
            .copied()
            .collect();
        for key in keys {
            self.chat_actions.translated.remove(&key);
            self.chat_actions.translated_auto.remove(&key);
        }
        self.ai.auto_tr_queue.retain(|(cid, _, _)| *cid != chat_id);
        self.ai.auto_tr_pending.retain(|(cid, _)| *cid != chat_id);
    }

    pub(crate) fn ai_auto_translate_set(&mut self, chat_id: i64, message_id: i64, text: String) {
        self.ai.auto_tr_pending.remove(&(chat_id, message_id));
        if text.trim().is_empty() {
            return;
        }
        self.chat_actions
            .translated
            .insert((chat_id, message_id), text);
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
                let text = {
                    let plain = message.content.plain_text().trim();
                    if plain.is_empty() {
                        message.text.trim()
                    } else {
                        plain
                    }
                };
                if text.is_empty() {
                    continue;
                }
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
                        let excluded = translate_excluded_codes(&self.settings);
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
        if self.settings.net_extra.provider_chat == 3 {
            if let Some((endpoint, format, api_key, model)) = self.ai_takeover_target() {
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::Builder::new()
                    .name("ai-auto-translate".to_string())
                    .spawn(move || {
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
                            // 自动翻译只走默认头（含 APP 来源字段）；供应商自定义头用于正式 AI 对话。
                            headers: &[],
                        };
                        let result = client.generate(&messages).map(|reply| reply.text.trim().to_string());
                        let _ = tx.send((chat_id, message_id, result));
                    })
                    .ok();
                self.ai.auto_tr_rx = Some(rx);
                return;
            }
        }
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

    /// 收 AI 自动翻译回包（由 pump_ai 调用）。
    pub(crate) fn ai_auto_translate_poll(&mut self) {
        let Some(rx) = &self.ai.auto_tr_rx else {
            return;
        };
        match rx.try_recv() {
            Ok((chat_id, message_id, Ok(text))) => {
                self.ai.auto_tr_rx = None;
                self.ai_auto_translate_set(chat_id, message_id, text);
            }
            Ok((_, _, Err(_))) => self.ai.auto_tr_rx = None,
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.ai.auto_tr_rx = None,
        }
    }
}

pub(crate) fn translate_target_code(settings: &crate::settings::Settings) -> &'static str {
    // 与设置页同一个目录（0 = 跟随语言包，1..=12 = NetExtra::target_langs 下标 + 1）。
    crate::translate::target_code(settings.translate.target, settings.language.index)
}

/// 翻译页「不翻译哪些语言」：设置里存的是 NetExtra::target_langs 下标，这里映射成语言码。
fn translate_excluded_codes(settings: &crate::settings::Settings) -> Vec<String> {
    const CODES: [&str; 12] = [
        "zh-CN", "zh-TW", "en", "ja", "ru", "es", "de", "fr", "ko", "it", "pt", "ar",
    ];
    settings
        .net_extra
        .do_not_translate
        .iter()
        .filter_map(|index| CODES.get(*index).copied())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_code_maps_settings_index() {
        // 0 = 跟随语言包（默认中文界面 → zh-CN）；1..=12 = 设置页目录下标。
        let mut settings = crate::settings::Settings::default();
        settings.translate.target = 0;
        assert_eq!(translate_target_code(&settings), "zh-CN");
        settings.translate.target = 1;
        assert_eq!(translate_target_code(&settings), "zh-CN");
        settings.translate.target = 2;
        assert_eq!(translate_target_code(&settings), "zh-TW");
        settings.translate.target = 3;
        assert_eq!(translate_target_code(&settings), "en");
        // 界面语言换成日语后「跟随语言包」跟着变。
        settings.translate.target = 0;
        settings.language.index = 7;
        assert_eq!(translate_target_code(&settings), "ja");
        // 越界值回落 zh-CN，不 panic。
        settings.translate.target = 99;
        assert_eq!(translate_target_code(&settings), "zh-CN");
    }
}
