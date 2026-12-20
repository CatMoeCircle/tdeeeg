//! Bot 内联按钮回调：请求入队、响应分发、Toast / Alert 与 URL 打开。
//!
//! TDLib `getCallbackQueryAnswer` 的响应不是 update，必须按请求 key 收口：
//! - `show_alert = false` 且 `text` 非空 → 全局 Toast；
//! - `show_alert = true` 且 `text` 非空 → 统一信息型弹窗（V5）；
//! - `url` 非空 → 下一帧走统一 `open_link`，内部链接 / 外链共用同一出口；
//! - TDLib 错误或队列超时 → Toast 错误 + 日志（V3，禁止静默）。
//!
//! 回包处理不依赖当前会话与窗口焦点：用户切走会话或窗口在后台时，
//! 迟到的回调结果仍然会落到 Toast / Alert 队列。

use super::*;
use crate::store::models::InlineKeyboardButton;
use crate::tdlib::api::td_api as td;
use crate::ui::components::toast;
use crate::ui::overlays::bot_callback::Alert;

impl App {
    /// 点击内联键盘的回调按钮：入队 `getCallbackQueryAnswer`。
    ///
    /// 每次点击用独立序号，避免同一条消息上连续点不同按钮时被 `RequestQueue`
    /// 的 key 去重吞掉；响应统一在 [`App::on_bot_callback_answer`] 里处理。
    pub(crate) fn request_bot_callback(
        &mut self,
        chat_id: i64,
        message_id: i64,
        button: &InlineKeyboardButton,
    ) {
        if button.kind == "inlineKeyboardButtonTypeCallbackWithPassword" {
            eprintln!(
                "[bot-callback] 暂不支持 CallbackWithPassword: chat={chat_id} message={message_id}"
            );
            toast::warning("own.bot_callback.password_unsupported");
            return;
        }
        if button.kind == "inlineKeyboardButtonTypeCallbackGame" {
            eprintln!("[bot-callback] 暂不支持 CallbackGame: chat={chat_id} message={message_id}");
            toast::warning("own.bot_callback.game_unsupported");
            return;
        }
        let Some(data) = button.callback_data.as_ref() else {
            eprintln!("[bot-callback] 回调按钮缺少 data: chat={chat_id} message={message_id}");
            toast::warning("own.bot_callback.missing_data");
            return;
        };

        let payload = td::CallbackQueryPayload::callbackQueryPayloadData { data: data.clone() };
        self.bot_callback_seq = self.bot_callback_seq.wrapping_add(1);
        let key = format!(
            "callback_query:{chat_id}:{message_id}:{}",
            self.bot_callback_seq
        );
        let chat_title = self
            .chats
            .get(chat_id)
            .map(|chat| chat.title.clone())
            .unwrap_or_default();
        if !self.queue.push(
            key.clone(),
            Priority::High,
            td::get_callback_query_answer(chat_id, message_id, payload),
        ) {
            eprintln!("[bot-callback] 请求未能入队: chat={chat_id} message={message_id} key={key}");
            toast::error("own.appdata.he_request_queue_is_busy_please_tr_799faf35");
        } else {
            self.bot_callback_titles.insert(key, chat_title);
        }
    }

    /// `callbackQueryAnswer` 正常回包：按 `show_alert` 分流 Toast / Alert。
    pub(crate) fn on_bot_callback_answer(&mut self, extra: &str, update: &Value) {
        let kind = update
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if kind != "callbackQueryAnswer" {
            eprintln!("[bot-callback] 非预期回包 {kind} ({extra})");
            return;
        }
        let stored_title = self.bot_callback_titles.remove(extra);

        let text = update
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        let url = update
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        let show_alert = update
            .get("show_alert")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if !url.is_empty() {
            self.pending_bot_callback_links.push_back(url.to_string());
        }
        if text.is_empty() {
            eprintln!(
                "[bot-callback] 空文案回包 ({extra}) show_alert={show_alert} has_url={}",
                !url.is_empty()
            );
            return;
        }

        if !show_alert {
            toast::info(text.to_string());
            return;
        }

        let chat_title = stored_title
            .filter(|title| !title.trim().is_empty())
            .or_else(|| {
                extra
                    .strip_prefix("callback_query:")
                    .and_then(|rest| rest.split(':').next())
                    .and_then(|id| id.parse::<i64>().ok())
                    .and_then(|chat_id| self.chats.get(chat_id))
                    .map(|chat| chat.title.clone())
            })
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "Telegram".to_string());
        self.bot_callback_alerts.push_back(Alert {
            title: chat_title,
            text: text.to_string(),
        });
    }

    /// `callbackQueryAnswer` 错误回包（例如机器人超时未回答的 502）。
    pub(crate) fn on_bot_callback_error(&mut self, extra: &str, code: i64, message: &str) {
        self.bot_callback_titles.remove(extra);
        eprintln!("[bot-callback] 回调失败 code={code} ({extra}): {message}");
        let detail = if message.trim().is_empty() {
            crate::i18n::tr_owned("own.appdata.dlib_request_failed_1e43e1a1")
        } else {
            message.to_string()
        };
        toast::error(crate::i18n::tr_fmt("own.bot_callback.failed", &[detail]));
    }

    /// 请求队列超时回收：回调请求没有回包时也必须给可见错误。
    pub(crate) fn on_bot_callback_timeout(&mut self, key: &str) {
        self.bot_callback_titles.remove(key);
        eprintln!("[bot-callback] 回调超时 ({key})");
        toast::error("own.appdata.dlib_request_timed_out_cdccdfb6");
    }

    /// 绘制队首 Alert 弹窗（V5：`settings_kit::modal_dialog`）；关闭后继续显示下一条。
    pub(crate) fn show_bot_callback_alert(&mut self, ctx: &egui::Context) {
        let Some(alert) = self.bot_callback_alerts.front() else {
            return;
        };
        if crate::ui::overlays::bot_callback::show_alert(ctx, alert) {
            self.bot_callback_alerts.pop_front();
            ctx.request_repaint();
        }
    }
}
