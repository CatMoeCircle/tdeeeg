//! 私聊 AI 接管的 App 侧运行时：收消息、排队、按时机/时段调用模型、发送回复。
//!
//! 纯逻辑（配置映射 / prompt / 回复清洗）在 crate::ai::takeover；这里只管
//! 「什么时候真去调模型」和「怎么发出去」。
//!
//! 已知降级（有、这里没有）：风格画像总结、上下文压缩摘要、贴纸/自定义表情
//! 统计与 {{sticker:id}} 发送、10 分钟限速表。设置页对应按钮暂保留占位提示。

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError};

use serde_json::json;

use crate::ai::protocol::{ChatClient, Format};
use crate::ai::takeover::{self, Config};
use eframe::egui;

use super::App;

/// 一个等待回复的私聊：到期时间 + 最新对方消息 id。
#[derive(Debug, Clone, Copy)]
struct PendingChat {
    due: f64,
    newest_id: i64,
}

#[derive(Default)]
pub(crate) struct TakeoverRuntime {
    pending: HashMap<i64, PendingChat>,
    /// 最近的对话（outgoing, text）；只保留 20 条，用于 prompt 例句与上下文。
    recent: HashMap<i64, Vec<(bool, String)>>,
    /// 正在等模型回包的聊天（同一时间只跑一个）。
    inflight: Option<i64>,
    reply_rx: Option<Receiver<Result<String, String>>>,
    last_activity: f64,
    /// 每个聊天的回复时间戳（10 分钟窗口最多 20 条，防刷屏）。
    reply_times: HashMap<i64, Vec<f64>>,
}

impl TakeoverRuntime {
    pub fn new() -> Self {
        Self::default()
    }
}

impl App {
    /// updateNewMessage 钩子：记录最近对话、排一个延迟回复。
    pub(crate) fn ai_takeover_on_message(
        &mut self,
        cfg: &Config,
        chat_title: &str,
        chat_id: i64,
        message_id: i64,
        outgoing: bool,
        date: i64,
        text: &str,
        now: f64,
    ) {
        let Some(chat_cfg) = cfg.chat(chat_id, chat_title) else {
            return;
        };
        if !cfg.enabled || !chat_cfg.enabled || text.trim().is_empty() {
            return;
        }
        // 超过 5 分钟的旧消息不补回复（离线补播）。
        let age = crate::store::models::unix_now() - date;
        if !outgoing && (age > 300 || age < -300) {
            return;
        }
        let recent = self.ai_takeover.recent.entry(chat_id).or_default();
        recent.push((outgoing, text.trim().to_string()));
        if recent.len() > 20 {
            let overflow = recent.len() - 20;
            recent.drain(0..overflow);
        }
        if outgoing {
            // 本人手动回复了：取消还没发出的自动回复（AI 自己发的在 inflight 里除外）。
            if self.ai_takeover.inflight != Some(chat_id) {
                self.ai_takeover.pending.remove(&chat_id);
            }
            return;
        }
        let due = now + chat_cfg.delay_sec.max(0) as f64;
        self.ai_takeover
            .pending
            .entry(chat_id)
            .and_modify(|pending| {
                pending.newest_id = message_id;
            })
            .or_insert(PendingChat {
                due,
                newest_id: message_id,
            });
    }

    /// 每帧 tick：维护活跃时间、收模型结果、到点就生成回复。
    pub(crate) fn ai_takeover_tick(&mut self, ctx: &eframe::egui::Context) {
        let now = ctx.input(|input| input.time);
        let user_active = ctx.input(|input| {
            input.pointer.any_down()
                || input.pointer.any_click()
                || input.pointer.delta() != egui::Vec2::ZERO
                || input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Paste(_)
                    )
                })
        });
        if user_active {
            self.ai_takeover.last_activity = now;
        }
        let focused = ctx.input(|input| input.focused);
        let idle = now - self.ai_takeover.last_activity;

        // 1) 收模型回包。
        if let Some(rx) = &self.ai_takeover.reply_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.ai_takeover.reply_rx = None;
                    let chat_id = self.ai_takeover.inflight.take().unwrap_or(0);
                    if chat_id != 0 {
                        self.ai_takeover_finish(chat_id, result, now);
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.ai_takeover.reply_rx = None;
                    self.ai_takeover.inflight = None;
                }
            }
        }

        // 2) 到点生成。
        if self.ai_takeover.inflight.is_some() || self.ai_takeover.reply_rx.is_some() {
            return;
        }
        let cfg = Config::from_extra(&self.settings.ai_extra);
        if !cfg.enabled || !takeover::activation_allows(&cfg, focused, idle) {
            return;
        }
        let hour = local_hour();
        if !takeover::hour_allows(&cfg, hour) {
            return;
        }
        let due = self
            .ai_takeover
            .pending
            .iter()
            .filter(|(_, pending)| pending.due <= now)
            .map(|(chat_id, _)| *chat_id)
            .next();
        let Some(chat_id) = due else {
            return;
        };
        // 限速：同一聊天 10 分钟内最多 20 条自动回复。
        let times = self.ai_takeover.reply_times.entry(chat_id).or_default();
        times.retain(|at| now - *at < 600.0);
        if times.len() >= 20 {
            let title = self
                .chats
                .get(chat_id)
                .map(|chat| chat.title.clone())
                .unwrap_or_default();
            self.ai_takeover_status(
                &title,
                "own.appdata.last_failure_too_many_replies_within_10_minutes_auto_reply_pause",
            );
            self.ai_takeover.pending.remove(&chat_id);
            return;
        }
        let Some(chat_title) = self.chats.get(chat_id).map(|chat| chat.title.clone()) else {
            self.ai_takeover.pending.remove(&chat_id);
            return;
        };
        let Some(chat_cfg) = cfg.chat(chat_id, &chat_title).cloned() else {
            self.ai_takeover.pending.remove(&chat_id);
            return;
        };
        let Some((endpoint, format, api_key, model, headers)) = self.ai_takeover_target() else {
            self.ai_takeover_status(
                &chat_title,
                "own.appdata.last_failure_ai_provider_model_not_configured_settings_ai",
            );
            self.ai_takeover.pending.remove(&chat_id);
            return;
        };
        let recent = self
            .ai_takeover
            .recent
            .get(&chat_id)
            .cloned()
            .unwrap_or_default();
        let self_name = self.profile.0.clone();
        let messages = takeover::build_messages(&cfg, &chat_cfg, &self_name, &chat_title, &recent);
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = self.send(td_chat_action_typing(chat_id));
        std::thread::Builder::new()
            .name("ai-takeover".to_string())
            .spawn(move || {
                let headers =
                    crate::ai::protocol::parse_custom_headers(&headers).unwrap_or_default();
                let client = ChatClient {
                    format,
                    endpoint: &endpoint,
                    api_key: &api_key,
                    model: &model,
                    tools: &[],
                    effort: None,
                    max_output_tokens: Some(800),
                    hosted_web_search: false,
                    headers: &headers,
                };
                let result = client.generate(&messages).map(|reply| reply.text);
                let _ = tx.send(result);
            })
            .ok();
        self.ai_takeover.reply_rx = Some(rx);
        self.ai_takeover.inflight = Some(chat_id);
        self.ai_takeover.pending.remove(&chat_id);
    }

    /// 解析接管用的供应商 / 模型（第一个可用供应商的第一个模型）。
    pub(crate) fn ai_takeover_target(&self) -> Option<(String, Format, String, String, String)> {
        let extra = &self.settings.ai_extra;
        let provider = extra
            .providers
            .iter()
            .find(|provider| !provider.api_key.trim().is_empty() && !provider.models.is_empty())?;
        let model = provider.models.first()?;
        Some((
            provider.endpoint.trim().trim_end_matches('/').to_string(),
            Format::of_index(provider.format),
            provider.api_key.clone(),
            model.id.clone(),
            provider.headers.clone(),
        ))
    }

    fn ai_takeover_finish(&mut self, chat_id: i64, result: Result<String, String>, now: f64) {
        let Some(chat_title) = self.chats.get(chat_id).map(|chat| chat.title.clone()) else {
            return;
        };
        match result {
            Ok(text) => {
                let Some(reply) = takeover::clean_reply(&text) else {
                    self.ai_takeover_status(&chat_title, "上次失败：模型返回了空消息");
                    return;
                };
                let request = json!({
                    "@type": "sendMessage",
                    "chat_id": chat_id,
                    "input_message_content": {
                        "@type": "inputMessageText",
                        "text": { "@type": "formattedText", "text": reply, "entities": [] }
                    }
                });
                if let Err(error) =
                    self.send_result(crate::tdlib::api::TdRequest::from_value(request))
                {
                    self.ai_takeover_status(
                        &chat_title,
                        &crate::i18n::tr_named(
                            "own.appdata.last_failure_error",
                            &[("error", &error.to_string())],
                        ),
                    );
                    return;
                }
                self.ai_takeover
                    .recent
                    .entry(chat_id)
                    .or_default()
                    .push((true, reply.clone()));
                self.ai_takeover
                    .reply_times
                    .entry(chat_id)
                    .or_default()
                    .push(now);
                self.ai_takeover_status(&chat_title, "own.appdata.auto_replied_just_now");
            }
            Err(error) => self.ai_takeover_status(
                &chat_title,
                &crate::i18n::tr_named(
                    "own.appdata.last_failure_error",
                    &[("error", &error.to_string())],
                ),
            ),
        }
    }

    pub(crate) fn ai_takeover_status(&mut self, chat_title: &str, status: &str) {
        if let Some(chat) = self
            .settings
            .ai_extra
            .takeover_chats
            .iter_mut()
            .find(|chat| chat.title == chat_title)
        {
            chat.status = status.to_string();
            if status == "own.appdata.auto_replied_just_now" {
                chat.session_len = chat.session_len.saturating_add(1);
            }
        }
    }
}

fn td_chat_action_typing(chat_id: i64) -> crate::tdlib::api::TdRequest {
    crate::tdlib::api::TdRequest::from_value(json!({
        "@type": "sendChatAction",
        "chat_id": chat_id,
        "action": { "@type": "chatActionTyping" }
    }))
}

/// 本地小时（0..23）。
fn local_hour() -> u8 {
    let secs = crate::store::models::unix_now();
    let local_offset = local_utc_offset_secs();
    (((secs + local_offset) / 3600) % 24) as u8
}

fn local_utc_offset_secs() -> i64 {
    // 没有 chrono：用标准库拿系统本地时区偏移（Windows 上 LetOfflineLib 行为由 CRT 处理）。
    #[cfg(windows)]
    {
        // `localtime` 的时区差通过 GetTimeZoneInformation 更可靠，但这里只需要小时级别；
        // 用 TZ 环境变量兜底，取不到返回 0（UTC）。
        if let Ok(tz) = std::env::var("TD_UTC_OFFSET") {
            if let Ok(value) = tz.parse::<i64>() {
                return value;
            }
        }
        8 * 3600
    }
    #[cfg(not(windows))]
    {
        std::env::var("TD_UTC_OFFSET")
            .ok()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0)
    }
}
