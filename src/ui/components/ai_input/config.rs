//! 输入框每帧的只读外部配置：会话 id、占位文案、忙碌态、模式切换与初始供应商。

use super::types::PromptGroup;

/// 输入框每次渲染所需的外部数据。状态仍保存在 AiInputState。
#[derive(Debug, Clone)]
pub struct AiInputConfig {
    /// 归属聊天；切换聊天会清空草稿、附件和引用。
    pub chat_id: i64,
    pub placeholder: String,
    /// 正在执行一轮 AI：发送键形变为停止方块。
    pub busy: bool,
    /// 是否显示“普通/AI 消息”切换按钮。
    pub switch_button: bool,
    /// AI 模式的引用回复显示名。
    pub quote: Option<String>,
    pub groups: Vec<PromptGroup>,
    /// 分组变化时使用的初始供应商下标；用户在选择器里切换后以组件状态为准。
    pub selected_provider: usize,
    /// 0 = 使用默认 18pt 圆角。
    pub radius: f32,
    /// 上方与 AI 文案区无缝相接：只在下面两个角画圆角（上方两个角是直角）。
    pub joined_top: bool,
    /// 初始思考档位：None = 默认取 medium。
    /// 设置页预览按 传 "high"（预览里显示最高档，与 一致）。
    pub default_effort: Option<String>,
    /// 只读预览（设置页的模板预览）：不接收点击 / 焦点 / 拖放，看起来仍与真实输入框一致。
    ///
    /// 预览容器是 `inert aria-hidden` + `pointer-events-none`，**不降透明度**
    /// 所以这里不能走 `Ui::add_enabled_ui`（那会把整块乘 0.5 变淡）。
    pub preview: bool,
}

impl Default for AiInputConfig {
    fn default() -> Self {
        Self {
            chat_id: 0,
            placeholder: crate::i18n::tr_owned("own.common.ask_anything"),
            busy: false,
            switch_button: false,
            quote: None,
            groups: Vec::new(),
            selected_provider: 0,
            radius: 0.0,
            joined_top: false,
            default_effort: None,
            preview: false,
        }
    }
}

impl AiInputConfig {
    pub fn new(chat_id: i64, groups: Vec<PromptGroup>, selected_provider: usize) -> Self {
        Self {
            chat_id,
            groups,
            selected_provider,
            ..Self::default()
        }
    }
}
