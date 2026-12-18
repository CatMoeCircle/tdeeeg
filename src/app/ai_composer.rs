//! 聊天内 AI 输入框与业务状态的桥接层（task-9 交付；由 task-10 集成任务注册）。
//!
//! 组件本体在 `ui::components::ai_input`（纯 UI，不认识 App）；本文件只做两件事：
//! 1. 执行 `AiInputState` 产出的 `AiComposerRequest`（附件选择 / 切模式 /
//!    会话管理 / 跳引用 / 无 runtime 时的发送兜底）；
//! 2. 给消息页提供模式判定、布局高度提示与引用显示名。
//!
//! **注册（task-10 集成任务）**：在 `src/app.rs` 的 mod 列表里加一行 `mod ai_composer;`。
//! 注册前本文件不参与编译；注册后 `cargo test ai_composer` 会跑本文件的测试。

use super::*;
use crate::ui::components::ai_input::{self, AiComposerRequest};

impl App {
    /// AI 输入框模式是否激活（设置或截图调试钩子 `TD_AI_INPUT`）。
    pub(crate) fn ai_composer_active(&self) -> bool {
        ai_input::ai_mode_active(&self.settings.ai_extra)
    }

    /// 普通输入框的 AI 切换钮：切到 AI 输入框（持久化由 Autosave 指纹自动完成）。
    pub(crate) fn ai_composer_activate(&mut self) {
        ai_input::set_ai_mode(&mut self.settings.ai_extra, true);
        // 普通输入条的草稿带进 AI 输入框，切模式不丢已输入内容（AiPromptBar 同样行为）。
        let draft = self.draft.clone();
        if !draft.is_empty() && self.ai_input.text().is_empty() {
            self.ai_input.set_text(draft);
        }
        self.ai_input.focus();
    }

    /// AI 模式下消息页在绘制前预留的输入条高度。
    pub(crate) fn ai_composer_height(&self) -> f32 {
        self.ai_input.height_hint()
    }

    /// AI 模式的引用回复显示名（引用目标来自普通消息输入框的回复状态）。
    ///
    /// 消息列表在消息区绘制期间被移到组件层，所以由调用方把列表传进来。
    pub(crate) fn ai_quote_name(
        &self,
        messages: &[crate::store::message::MessageView],
    ) -> Option<String> {
        let id = self.chat_actions.composer.reply_to?;
        messages
            .iter()
            .find(|message| message.id == id)
            .map(|message| message.sender.clone())
    }

    /// 执行一条输入框请求。没有 LLM runtime 时只做不丢内容的兜底，不发生网络请求。
    pub(crate) fn ai_composer_execute(&mut self, request: AiComposerRequest) {
        match request {
            AiComposerRequest::ExitAiMode => {
                ai_input::set_ai_mode(&mut self.settings.ai_extra, false);
                self.ai_input.focus();
            }
            AiComposerRequest::PickAttachments => {
                for path in ai_pick_images() {
                    self.ai_input.add_attachment(path);
                }
                self.ai_input.focus();
            }
            AiComposerRequest::OpenConversations => {
                self.ai_dialog.open = true;
                self.ai_refresh_settings_conversations();
            }
            AiComposerRequest::JumpQuote => {
                if let Some(id) = self.chat_actions.composer.reply_to {
                    self.jump_to_message(id);
                }
            }
            AiComposerRequest::Stop => self.ai_cancel(),
            AiComposerRequest::Send(payload) => {
                if !self.ai_start_turn(payload.clone()) {
                    // 没发出去（未配供应商 / 没打开会话）：把内容放回输入框，草稿不丢。
                    self.ai_input.restore_payload(payload);
                }
            }
        }
    }
}

/// 本机图片选择器。
fn ai_pick_images() -> Vec<String> {
    crate::filedlg::FileDialog::new()
        .set_title("选择图片")
        .add_filter(
            "图片",
            &["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif"],
        )
        .pick_files()
        .unwrap_or_default()
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_mode_activation_round_trips_through_app_settings() {
        let mut app = App::new_headless();
        app.settings.ai_extra.input_ai = false;
        app.settings.ai_extra.switch_button = true;
        assert!(!app.ai_composer_active());
        app.ai_composer_activate();
        assert!(app.ai_composer_active());
        app.ai_composer_execute(AiComposerRequest::ExitAiMode);
        assert!(!app.ai_composer_active());
    }

    #[test]
    fn conversations_request_opens_the_conversation_dialog() {
        let mut app = App::new_headless();
        app.ai_composer_execute(AiComposerRequest::OpenConversations);
        assert!(app.ai_dialog.open);
    }

    #[test]
    fn send_without_provider_restores_draft_instead_of_dropping_it() {
        let mut app = App::new_headless();
        app.settings.ai_extra.input_ai = true;
        app.ai_input.set_text("请总结一下");
        let payload = app.ai_input.take_send_payload().expect("payload");
        assert!(app.ai_input.text().is_empty());
        app.ai_composer_execute(AiComposerRequest::Send(payload));
        assert_eq!(app.ai_input.text(), "请总结一下");
        assert!(app.ai_input.attachments().is_empty());
    }

    #[test]
    fn jump_quote_request_targets_the_replied_message() {
        let mut app = App::new_headless();
        app.mock = true;
        app.chat_actions.composer.reply_to = Some(77);
        app.ai_composer_execute(AiComposerRequest::JumpQuote);
        assert_eq!(app.message_detail.jump_state.target, Some(77));
    }

    #[test]
    fn height_hint_defaults_before_the_first_ai_frame() {
        let app = App::new_headless();
        assert!(app.ai_composer_height() > 0.0);
    }
}
