//! Screenshot debug hooks (debug builds only).

use super::ai_runtime::AiApprovalView;
use super::*;

impl App {
    /// 截图调试钩子（仅 debug 构建）：TD_AI_ACTIVITY / TD_AI_DIALOG / TD_TRANSLATE_BAR。
    pub(crate) fn ai_debug_hooks(&mut self, chat_id: i64) {
        #[cfg(debug_assertions)]
        {
            use crate::ai::host::AiActivityEntry;
            if std::env::var_os("TD_AI_DIALOG").is_some() && !self.ai_dialog.open {
                self.ai_dialog.open = true;
                if self.ai.store.list(chat_id).is_empty() {
                    for title in ["周末拍照计划", "改签机票的退票规则", "把这周的讨论总结一下"]
                    {
                        self.ai.store.create(chat_id, title);
                    }
                    self.ai_refresh_settings_conversations();
                }
            }
            if std::env::var_os("TD_AI_ACTIVITY").is_some() {
                let needs_seed = self
                    .ai
                    .turns
                    .get(&chat_id)
                    .map(|turn| turn.entries.is_empty())
                    .unwrap_or(true);
                if needs_seed {
                    let entries = vec![
                        AiActivityEntry {
                            id: "demo-user".into(),
                            kind: "user".into(),
                            text: "帮我总结一下今天的消息".into(),
                            status: "ok".into(),
                            ..Default::default()
                        },
                        AiActivityEntry {
                            id: "demo-think".into(),
                            kind: "thinking".into(),
                            text: "先看看最近几条消息，再决定要不要再翻历史……".into(),
                            status: "ok".into(),
                            thought_ms: Some(1250),
                            ..Default::default()
                        },
                        AiActivityEntry {
                            id: "demo-out".into(),
                            kind: "output".into(),
                            text: "今天的消息主要围绕三件事：\n\n- **桌面端 12.1** 已发布\n- 前端组确认了新的图标规范\n- 产品组在等暗色模式对比度反馈\n\n需要我展开哪一条？".into(),
                            status: "ok".into(),
                            ..Default::default()
                        },
                        AiActivityEntry {
                            id: "demo-tool".into(),
                            kind: "tool".into(),
                            text: "search_messages".into(),
                            input: Some("{\n  \"query\": \"12.1\",\n  \"limit\": 10\n}".into()),
                            output: Some("{\"tool\":\"search_messages\",\"returned\":3}".into()),
                            status: "ok".into(),
                            ..Default::default()
                        },
                    ];
                    let turn = self.ai.turn_mut(chat_id);
                    turn.entries = entries;
                    turn.busy = false;
                    turn.approval = Some(AiApprovalView {
                        title: "在聊天「设计组」发送消息：「好的，我看一下」".into(),
                        reason: "模型想向当前会话发一条确认消息".into(),
                    });
                    self.ai_strip.expanded = true;
                }
            }
        }
    }
}

impl App {
    /// 截图调试：TD_TRANSLATE_DEMO=1 给当前会话前两条文本消息灌示例译文；
    /// TD_TRANSLATE_MODE=0/1/2 覆盖展示方式（弹窗模式用右键「翻译」打开真弹窗验收）。
    pub(crate) fn ai_translate_debug_seed(&mut self, chat_id: i64) {
        #[cfg(debug_assertions)]
        {
            if std::env::var_os("TD_TRANSLATE_DEMO").is_none() {
                return;
            }
            if let Some(mode) = std::env::var("TD_TRANSLATE_MODE")
                .ok()
                .and_then(|value| value.parse::<usize>().ok())
            {
                self.settings.translate.mode = mode.min(2);
            }
            if self.ai.translate_debug_seeded {
                return;
            }
            let ids: Vec<i64> = self
                .messages
                .iter()
                .filter(|message| !message.text.trim().is_empty())
                .take(2)
                .map(|message| message.id)
                .collect();
            if ids.is_empty() {
                return;
            }
            for (index, message_id) in ids.iter().enumerate() {
                self.chat_actions.set_translation(
                    chat_id,
                    *message_id,
                    format!(
                        "「译文示例 {}」这是一条本地演示译文，用来验收三种翻译展示方式。",
                        index + 1
                    ),
                    crate::translate::Provider::Telegram,
                );
            }
            // 截图调试：把一条未译文本标成「翻译进行中」，供验收原位替换扫光动画。
            if std::env::var_os("TD_TRANSLATE_PENDING_DEMO").is_some() {
                if let Some(message) = self.messages.iter().find(|message| {
                    !message.text.trim().is_empty()
                        && !self
                            .chat_actions
                            .translated
                            .contains_key(&(chat_id, message.id))
                }) {
                    crate::ui::pages::message::translation::begin_request(message.id);
                }
            }
            self.ai.translate_debug_seeded = true;
        }
    }
}
