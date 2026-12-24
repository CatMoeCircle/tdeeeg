//! 聊天内 AI 输入框与业务状态的桥接层（task-9 交付；由 task-10 集成任务注册）。
//!
//! 组件本体在 `ui::components::ai_input`（纯 UI，不认识 App）；本文件只做两件事：
//! 1. 执行 `AiInputState` 产出的 `AiComposerRequest`（附件选择 / 切模式 /
//!    会话管理 / 跳引用 / 无 runtime 时的发送兜底）；
//! 2. 给消息页提供模式判定、布局高度提示与引用显示名。
//!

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
    ///
    /// 上下文用量行已经画进卡片内部，卡片的实测高度已包含它；
    /// 这里再加 26pt 会让输入框到屏幕底边多出一条空白。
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
                match ai_pick_images() {
                    crate::filedlg::PickFiles::Picked(paths) => {
                        self.ai_apply_picked_images(paths);
                    }
                    // 取消无动作；Android 返回 Pending，选完后由 App 轮询调
                    // [Self::ai_apply_picked_images]。
                    crate::filedlg::PickFiles::Cancelled | crate::filedlg::PickFiles::Pending => {}
                }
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

    /// AI 输入框选好本机图片后的落地：逐个加入附件并聚焦输入框。
    pub(crate) fn ai_apply_picked_images(&mut self, paths: Vec<std::path::PathBuf>) {
        for path in paths {
            self.ai_input
                .add_attachment(path.to_string_lossy().into_owned());
        }
        self.ai_input.focus();
    }
}

/// 本机图片选择器。
fn ai_pick_images() -> crate::filedlg::PickFiles {
    crate::filedlg::FileDialog::new(crate::filedlg::PickPurpose::AiImages)
        .set_title("own.common.choose_image")
        .add_filter(
            "AttachPhoto",
            &["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif"],
        )
        .pick_files()
}
