//! 消息 AI 摘要的业务侧：TDLib `summarizeMessage` 的请求 / 回包 / 失败重试。
//!
//! 显示层见 `ui/pages/message/summary.rs`，状态机见 `store::summary`。这里的几条规则
//!
//! - 请求语言沿用「设置 → 翻译 → 目标语言」
//! - `tone` 传空串（两边都不调语气）；
//! - 失败的报错落在消息上（摘要头里显示 + 点击重试），只打日志不弹全局 toast。

use serde_json::Value;

use super::App;
use crate::store::summary::SummaryClick;
use crate::tdlib::api::td_api as td;
use crate::tdlib::queue::Priority;

impl App {
    /// 点击摘要按钮 / 摘要头：首次请求 → 发 `summarizeMessage`；失败 → 重试；
    /// 已有结果 → 本地切换摘要 / 原文。
    pub(crate) fn on_summary_click(&mut self, message_id: i64) {
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        // 摘要切换会改这一行的高度；记下它现在的屏幕位置，接下来几帧按差值补回，
        // 避免「展开 / 收起消息跳一下」（贴底时内容高度一变整段会被往上拽）。
        self.pin_summary_row(message_id);
        match self.summaries.click(chat_id, message_id) {
            SummaryClick::Request => self.request_summary_message(chat_id, message_id),
            SummaryClick::Toggle | SummaryClick::Ignore => {}
        }
    }

    fn request_summary_message(&mut self, chat_id: i64, message_id: i64) {
        // 语言码只有一份目录（crate::translate::target_code），别再走 5 项数组。
        let language = self
            .settings
            .translate
            .target_code(self.settings.language.index)
            .to_owned();
        let _ = self.queue.push(
            format!("p0_summarize:{chat_id}:{message_id}"),
            Priority::High,
            td::summarize_message(chat_id, message_id, language, String::new()),
        );
    }

    /// `p0_summarize:{chat}:{message}` 的 `formattedText` 回包。
    pub(crate) fn on_summary_response(&mut self, extra: &str, update: &Value) {
        let Some((chat_id, message_id)) = parse_summary_extra(extra) else {
            return;
        };
        // 结果到达会把「加载中」换成摘要正文（行高一变贴底就拽内容），同样钉住这一行。
        self.pin_summary_row(message_id);
        self.summaries.apply_formatted(chat_id, message_id, update);
    }

    /// 请求失败：状态落到消息上（摘要头显示错误 + 点击重试），不弹全局 toast。
    pub(crate) fn on_summary_error(&mut self, extra: &str, message: &str) {
        let Some((chat_id, message_id)) = parse_summary_extra(extra) else {
            return;
        };
        eprintln!("[summary] 摘要失败（{message}）：{chat_id}/{message_id}");
        self.pin_summary_row(message_id);
        self.summaries.fail(chat_id, message_id, message);
    }

    /// 把某一行钉在它当前的屏幕位置：接下来几帧暂停贴底，滚动按差值补偿。
    fn pin_summary_row(&mut self, message_id: i64) {
        if let Some(rect) = self.message_detail.rows.message_rect(message_id) {
            self.message_detail.summary_anchor = Some((message_id, rect.top()));
            self.message_detail.summary_anchor_frames = 3;
        }
    }
}

/// 从 `p0_summarize:{chat_id}:{message_id}` 解析出 (chat_id, message_id)。
fn parse_summary_extra(extra: &str) -> Option<(i64, i64)> {
    let rest = extra.strip_prefix("p0_summarize:")?;
    let mut parts = rest.split(':');
    let chat_id = parts.next()?.parse::<i64>().ok()?;
    let message_id = parts.next()?.parse::<i64>().ok()?;
    Some((chat_id, message_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_summary_request_key() {
        assert_eq!(parse_summary_extra("p0_summarize:7:42"), Some((7, 42)));
        assert_eq!(parse_summary_extra("p0_summarize:7"), None);
        assert_eq!(parse_summary_extra("p0_summarize:7:x"), None);
        assert_eq!(parse_summary_extra("p0_translate:7:42"), None);
    }
}
