//! 公开数据类型（模型分组、发送请求、菜单行）与只读设置映射。

use super::config::AiInputConfig;
use crate::settings::ai::AiExtra;
use crate::ui::components::ai_icons;

/// 模型选择器里的一个供应商分组。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptGroup {
    pub name: String,
    /// ui::components::ai_icons 的品牌图标 key；None 时不画图标。
    pub icon: Option<&'static str>,
    pub models: Vec<PromptModel>,
}

impl PromptGroup {
    pub fn model(&self, index: usize) -> Option<&PromptModel> {
        self.models.get(index)
    }
}

/// 模型选择器里的一个模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptModel {
    pub id: String,
    pub name: String,
    /// 是否显示思考等级控件。
    pub thinks: bool,
    /// 是否允许图片附件。
    pub image: bool,
    /// 自定义档位名；空 = low / medium / high。
    pub levels: Vec<String>,
    /// 与 levels 一一对应的 API 参数值。
    pub values: Vec<String>,
}

/// 设置 → 输入框分组。只收集至少添加过一个模型的供应商。
pub fn groups_from_settings(extra: &AiExtra) -> Vec<PromptGroup> {
    let mut out = Vec::new();
    for provider in &extra.providers {
        if provider.models.is_empty() {
            continue;
        }
        let name = provider.name.trim();
        let name = if name.is_empty() {
            "own.common.not_configured"
        } else {
            name
        };
        let icon = ai_icons::all()
            .iter()
            .find(|item| item.key == provider.icon)
            .map(|item| item.key);
        let models = provider
            .models
            .iter()
            .map(|model| {
                let display = if model.name.trim().is_empty() {
                    model.id.trim()
                } else {
                    model.name.trim()
                };
                let mut levels = Vec::new();
                let mut values = Vec::new();
                for level in &model.thinking {
                    let level_name = level.level.trim();
                    if level_name.is_empty() || level_name.eq_ignore_ascii_case("off") {
                        continue;
                    }
                    levels.push(level_name.to_owned());
                    values.push(level.value.trim().to_owned());
                }
                PromptModel {
                    id: model.id.clone(),
                    name: display.to_owned(),
                    thinks: thinks(&model.id, model.think_on, &levels),
                    image: model.modality & 2 != 0,
                    levels,
                    values,
                }
            })
            .collect();
        out.push(PromptGroup {
            name: crate::i18n::tr_owned(name),
            icon,
            models,
        });
    }
    out
}
// ── 聊天输入框集成入口（业务层 / 消息页调用）────────────────────────

/// AI 输入框模式是否激活：设置里选了「AI」，或截图调试钩子 `TD_AI_INPUT`。
/// 只读设置，不写盘——持久化由 `settings::persist::Autosave` 按指纹自动完成。
pub fn ai_mode_active(extra: &AiExtra) -> bool {
    extra.input_ai || std::env::var_os("TD_AI_INPUT").is_some()
}

/// 切换输入框模式（设置 → AI 助手 → 聊天输入框的唯一来源）。
pub fn set_ai_mode(extra: &mut AiExtra, on: bool) {
    extra.input_ai = on;
}

/// 由设置构建聊天内 AI 输入框的每帧配置。
/// `chat_id`：当前会话 id（0 = 没进会话，不显示会话管理钮）；
/// `quote`：AI 模式引用回复的显示名。
pub fn composer_config(extra: &AiExtra, chat_id: i64, quote: Option<String>) -> AiInputConfig {
    let groups = groups_from_settings(extra);
    // 分组会跳过没有模型的供应商，设置里的原始供应商下标不能直接当分组下标用。
    let selected_provider = extra
        .providers
        .iter()
        .enumerate()
        .filter(|(_, provider)| !provider.models.is_empty())
        .position(|(index, _)| index == extra.selected_provider)
        .unwrap_or(0)
        .min(groups.len().saturating_sub(1));
    AiInputConfig {
        chat_id,
        placeholder: crate::i18n::tr_owned("own.common.ask_anything"),
        busy: false,
        switch_button: extra.switch_button,
        quote,
        groups,
        selected_provider,
        radius: 0.0,
        joined_top: false,
        default_effort: None,
        preview: false,
    }
}

/// 输入框动作交给业务层执行的最小请求集合（组件不直接跳页 / 弹框 / 发请求）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiComposerRequest {
    /// 切回普通消息输入框。
    ExitAiMode,
    /// 打开本机图片选择器（图片作为多模态附件随请求发送）。
    PickAttachments,
    /// 打开当前聊天的 AI 会话管理。
    OpenConversations,
    /// 跳到引用消息。
    JumpQuote,
    /// 停止正在跑的一轮（当前没有 runtime，保留动作语义）。
    Stop,
    /// 一次 AI 请求；没有 runtime 时业务层应把内容放回输入框并提示。
    Send(PromptSend),
}

/// 把组件动作翻译成业务层请求；纯映射，便于单测与消息页薄接入。
pub fn composer_requests(actions: Vec<AiInputAction>) -> Vec<AiComposerRequest> {
    actions
        .into_iter()
        .map(|action| match action {
            AiInputAction::Send(payload) => AiComposerRequest::Send(payload),
            AiInputAction::Stop => AiComposerRequest::Stop,
            AiInputAction::Attach => AiComposerRequest::PickAttachments,
            AiInputAction::SwitchMessage => AiComposerRequest::ExitAiMode,
            AiInputAction::Conversations => AiComposerRequest::OpenConversations,
            AiInputAction::JumpQuote => AiComposerRequest::JumpQuote,
        })
        .collect()
}
pub(super) fn thinks(id: &str, think_on: bool, custom: &[String]) -> bool {
    if !custom.is_empty() || think_on {
        return true;
    }
    let id = id.trim().to_ascii_lowercase();
    if id.is_empty() {
        return false;
    }
    const NON_THINKING: &[&str] = &[
        "embed",
        "rerank",
        "whisper",
        "tts",
        "audio",
        "image",
        "dall-e",
        "moderation",
        "vision",
        "transcribe",
        "ocr",
        "sd-",
        "stable-diffusion",
        "gpt-3",
        "gpt-4o",
        "gpt-4-turbo",
        "chatgpt-4o",
    ];
    !NON_THINKING.iter().any(|needle| id.contains(needle))
}
/// 发送给业务层的一次完整 AI 请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptSend {
    pub text: String,
    pub attachments: Vec<String>,
    pub provider: String,
    pub model: String,
    pub model_key: String,
    pub effort_level: String,
    pub effort_value: String,
    pub command: Option<String>,
}

/// 组件不会直接发请求；业务层处理这些动作即可。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiInputAction {
    Send(PromptSend),
    Stop,
    /// 打开系统图片选择器；拿到路径后调用 AiInputState::add_attachment。
    Attach,
    SwitchMessage,
    Conversations,
    JumpQuote,
}

/// 当前浮层。Sources 同时用于 + 菜单和输入中的 @ 来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiInputMenu {
    Sources,
    Command,
    Models,
    Effort,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiInputRowIcon {
    Paperclip,
    Ai(&'static str),
}

/// 浮层中的一行；供应商标题行不可选择。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiInputRow {
    pub key: String,
    pub name: String,
    pub desc: String,
    pub header: bool,
    pub nested: bool,
    pub disabled: bool,
    pub attach: bool,
    pub icon: Option<AiInputRowIcon>,
    pub tag: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TokenKind {
    At,
    Slash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Token {
    pub(super) kind: TokenKind,
    pub(super) query: String,
    pub(super) start: usize,
}
