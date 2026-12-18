//! 会话举报（reportChat 选项流）的 App 接线。
//!
//! 与「消息举报」不是同一件事：
//! - 消息举报走 reportChat(option_id = chatReportReason 枚举名)，一次请求就完，
//!   见 chat_actions::report_message；
//! - 会话举报走 reportChat(option_id = "") 起手，服务端按 reportChatResult* 逐步要求
//!   「选选项 → 补文字 → 选消息」，必须循环重发，直到 reportChatResultOk。
//!   选项 id 是服务端下发的二进制（reportOption.id），不能本地编造，本模块只搬运、不解释。
//!
//! 权限门控（V1）：入口只在 chat.can_be_reported 为真时渲染，见 ProfileData::can_report；
//! 执行端 open_report_chat 再判一次，不合法直接拒绝。

use super::*;

use crate::store::profile::ProfileData;
use crate::tdlib::api::td_api as td;
use serde_json::Value;

impl App {
    /// 「举报」入口：会话级举报。权限不合法时 toast 拒绝（V1 第二层防御）。
    pub(crate) fn open_report_chat(&mut self, chat_id: i64) {
        if self.mock {
            crate::ui::components::toast::warning("示例数据构建不能举报");
            return;
        }
        let allowed = self
            .profile_page
            .as_ref()
            .map(|data: &ProfileData| data.chat_id == Some(chat_id) && data.can_report())
            .unwrap_or(false);
        if !allowed {
            crate::ui::components::toast::warning("这个会话不支持举报");
            eprintln!("[report] 会话 {chat_id} 没有举报权限，拒绝打开举报弹窗");
            return;
        }
        // 状态只有一个出处：资料页每帧渲染的就是 `profile_ui`，所以弹窗状态必须写在它上面。
        self.profile_ui.open_report(chat_id);
        // 起手就要问一次：选项列表是服务端给的下发，不是客户端预设的。
        // 不发这一轮，弹窗里就只有一句「请选择举报原因」而没有可选项（点了没反应，V3）。
        self.submit_report_chat();
    }

    /// 关闭举报弹窗（取消 / 成功 / 点遮罩）。
    pub(crate) fn close_report_chat(&mut self) {
        self.profile_ui.close_report();
    }

    /// 提交一轮 reportChat。
    ///
    /// option_id 空 = 起手；否则 = 用户/服务端指定选项的重发。每次提交都置 pending，
    /// 回包到达后由 handle_report_chat_response 收敛。
    pub(crate) fn submit_report_chat(&mut self) {
        if !self.profile_ui.report_chat.is_open() || self.profile_ui.report_chat.pending {
            return;
        }
        let chat_id = self.profile_ui.report_chat.chat_id;
        let option_id = self.profile_ui.report_chat.option_id();
        let text = if self.profile_ui.report_chat.needs_text() {
            self.profile_ui.report_chat.comment.trim().to_owned()
        } else {
            String::new()
        };
        self.profile_ui.report_chat.pending = true;
        self.profile_ui.report_chat.error = None;
        let queued = self.queue.push(
            format!("report_chat:{chat_id}"),
            Priority::High,
            td::report_chat(chat_id, option_id, Vec::new(), text),
        );
        if !queued {
            // 队列繁忙：立刻回滚 pending，否则弹窗永远停在「举报中」（V3）。
            self.profile_ui.report_chat.pending = false;
            self.profile_ui.report_chat.error = Some("请求队列繁忙，请稍后重试".to_owned());
            crate::ui::components::toast::warning("请求队列繁忙，请稍后重试");
        }
    }

    /// report_chat:{chat_id} 的回包。返回 true 表示已消费。
    ///
    /// TDLib 的四态必须分别处理，不能一律当成功：
    /// - reportChatResultOk → 关弹窗 + toast 成功；
    /// - reportChatResultOptionRequired → 填选项，等用户选；
    /// - reportChatResultTextRequired → 填 option_id，切到文字阶段；
    /// - reportChatResultMessagesRequired → 需要选消息；本客户端只有会话级入口，
    ///   如实用说明失败，不假装成功。
    pub(crate) fn handle_report_chat_response(&mut self, kind: &str, update: &Value) -> bool {
        if !self.profile_ui.report_chat.is_open() {
            return false;
        }
        let state = &mut self.profile_ui.report_chat;
        state.pending = false;
        let mut finished = false;
        let handled = match kind {
            "reportChatResultOk" | "ok" => {
                finished = true;
                true
            }
            "reportChatResultOptionRequired" => {
                let title = update
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let options = report_options_from(update);
                if options.is_empty() {
                    // 服务端说有选项却没给：不给用户一个空弹窗，如实失败。
                    state.error = Some("服务端没有返回可选的举报原因".to_owned());
                    return true;
                }
                state.title = title;
                state.options = options;
                state.selected = None;
                true
            }
            "reportChatResultTextRequired" => {
                let option_id = update
                    .get("option_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let optional = update
                    .get("is_optional")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                state.text_option_id = Some(option_id);
                state.text_optional = optional;
                true
            }
            "reportChatResultMessagesRequired" => {
                state.error = Some("这条举报需要选中具体消息，请在消息右键菜单里举报".to_owned());
                true
            }
            _ => false,
        };
        if finished {
            // 借用先结束再关弹窗：close_report_chat 要写 self.report_chat。
            self.close_report_chat();
            // 成功提示（Telegram 审核会检查你的举报）。
            crate::ui::components::toast::success(crate::i18n::tr(
                "Reported2",
                "已提交举报，Telegram 审核团队会进行查看",
            ));
        }
        handled
    }

    /// report_chat:{chat_id} 的失败回包。
    pub(crate) fn handle_report_chat_error(&mut self, message: &str, code: i32) {
        if !self.profile_ui.report_chat.is_open() {
            return;
        }
        let text = if message.trim().is_empty() {
            "举报失败".to_owned()
        } else {
            format!("举报失败：{message}")
        };
        self.profile_ui.report_chat.pending = false;
        self.profile_ui.report_chat.error = Some(text.clone());
        crate::ui::components::toast::error(text);
        eprintln!("[report] reportChat 失败 code={code}");
    }
}

/// reportChatResultOptionRequired.options[] → 视图项。
///
/// id 是不透明的二进制（JSON 里常见 base64 串），这里既不解码也不重编码，
/// 原样保存以便下一轮原样回传。
fn report_options_from(update: &Value) -> Vec<crate::ui::pages::profile::ReportChatOption> {
    use crate::ui::pages::profile::ReportChatOption;
    update
        .get("options")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item.get("id").and_then(Value::as_str)?.to_owned();
                    let text = item
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    if id.is_empty() {
                        return None;
                    }
                    Some(ReportChatOption { id, text })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 允许侧：服务端下发两条原因，解析成可显示的选项且 id 原样保留。
    #[test]
    fn options_are_parsed_and_ids_kept_verbatim() {
        let update = json!({
            "@type": "reportChatResultOptionRequired",
            "title": "请选择原因",
            "options": [
                { "id": "c3BhbQ==", "text": "垃圾信息" },
                { "id": "dmlvbGVuY2U=", "text": "暴力" }
            ]
        });
        let options = report_options_from(&update);
        assert_eq!(options.len(), 2);
        assert_eq!(options[0].id, "c3BhbQ==");
        assert_eq!(options[1].text, "暴力");
    }

    /// 拒绝侧：id 为空 / 缺失的条目要被丢掉，不许渲染成点了没反应的项。
    #[test]
    fn options_without_id_are_dropped() {
        let update = json!({
            "@type": "reportChatResultOptionRequired",
            "title": "请选择原因",
            "options": [
                { "id": "", "text": "空 id" },
                { "text": "没有 id" },
                { "id": "b2s=", "text": "正常" }
            ]
        });
        let options = report_options_from(&update);
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].id, "b2s=");
    }
}
