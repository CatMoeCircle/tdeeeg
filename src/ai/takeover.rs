//! 私聊 AI 接管：配置映射与 prompt 组装（纯逻辑，可单测）。
//!
//! - 接管时机（始终 / 仅后台 / 闲置 N 分钟）+ 时段窗口；
//! - 每个私聊的「模仿我 / AI 身份」模式、补充设定、风格画像、回复延迟；
//! - system prompt 分段（身份声明 / 硬规则 / 输出规则 / 风格 / 例句 / 补充设定）
//! - 模型回复清洗（去代码围栏 / 前缀 / 包裹引号，截断）。

use super::protocol::ChatMessage;
use crate::settings::ai::{AiExtra, AiTakeoverChat};

/// 某个私聊的接管配置（从设置项映射，运行时只读）。
#[derive(Debug, Clone)]
pub struct ChatConfig {
    pub title: String,
    pub mode: usize,
    pub instructions: String,
    pub style: String,
    pub delay_sec: u32,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub enabled: bool,
    /// 0 始终 / 1 仅后台 / 2 闲置 N 分钟
    pub activation: usize,
    pub idle_minutes: u32,
    pub hour_from: u8,
    pub hour_to: u8,
    pub chats: Vec<ChatConfig>,
}

impl Config {
    pub fn from_extra(extra: &AiExtra) -> Self {
        Self {
            enabled: extra.takeover_enabled,
            activation: extra.takeover_activation,
            idle_minutes: extra.takeover_idle_minutes as u32,
            hour_from: extra.takeover_hour_from,
            hour_to: extra.takeover_hour_to,
            chats: extra
                .takeover_chats
                .iter()
                .map(|chat| chat_config(chat))
                .collect(),
        }
    }

    pub fn chat(&self, title: &str) -> Option<&ChatConfig> {
        self.chats
            .iter()
            .find(|chat| chat.title == title && chat.enabled)
    }
}

fn chat_config(chat: &AiTakeoverChat) -> ChatConfig {
    ChatConfig {
        title: chat.title.clone(),
        mode: chat.mode,
        instructions: chat.instructions.clone(),
        style: chat.style.clone(),
        delay_sec: chat.delay_sec,
        enabled: chat.enabled,
    }
}

/// 时段窗口（from <= hour < to；跨零点自动包裹；from == to = 全天）。
pub fn hour_allows(cfg: &Config, hour: u8) -> bool {
    if cfg.hour_from == cfg.hour_to {
        return true;
    }
    if cfg.hour_from < cfg.hour_to {
        hour >= cfg.hour_from && hour < cfg.hour_to
    } else {
        hour >= cfg.hour_from || hour < cfg.hour_to
    }
}

/// 时机是否满足：0 始终 / 1 窗口失焦 / 2 闲置达到门槛。
pub fn activation_allows(cfg: &Config, focused: bool, idle_secs: f64) -> bool {
    match cfg.activation {
        1 => !focused,
        2 => idle_secs >= cfg.idle_minutes as f64 * 60.0,
        _ => true,
    }
}

const OUTPUT_RULES: &str = "输出规则：\n- 只输出要发送的正文，不要解释、不要加引号或前缀。\n- 不要用 Markdown 语法。\n- 不编造没发生过的事实、金额、承诺。";

/// system prompt：模仿我 / AI 身份两套，加风格画像、例句与补充设定。
pub fn system_prompt(
    cfg: &Config,
    chat: &ChatConfig,
    self_name: &str,
    partner: &str,
    samples: &[String],
) -> String {
    let _ = cfg;
    let mut lines: Vec<String> = Vec::new();
    if chat.mode == 0 {
        lines.push(format!(
            "你在用「{self_name}」本人的 Telegram 账号，代替本人回复和「{partner}」的私聊。"
        ));
        lines.push("硬性要求：".to_string());
        lines.push("- 完全以本人身份说话，不要提 AI、助手、模型。".to_string());
        lines.push("- 不编造经历、不承诺见面/金额、不透露隐私。".to_string());
        lines.push("- 回复 1~2 句，尽量贴近本人平时的说话方式。".to_string());
        lines.push(OUTPUT_RULES.to_string());
        if !chat.style.trim().is_empty() {
            lines.push(format!(
                "本人风格画像（从最近对话总结出来，优先照它说话）：\n{}",
                chat.style.trim()
            ));
        }
        if !samples.is_empty() {
            lines.push("本人最近的原话（对照画像的例句）：".to_string());
            for sample in samples.iter().take(12) {
                lines.push(format!("- {sample}"));
            }
        } else {
            lines.push("没有例句：按简短、口语化的方式回复。".to_string());
        }
    } else {
        lines.push(format!(
            "你是 tdeeeg 客户端里的 AI，正在代替「{self_name}」接管和「{partner}」的私聊。"
        ));
        lines.push("规则：".to_string());
        lines.push("- 对方问起身份时如实说明你是 AI。".to_string());
        lines.push("- 回复 1~3 句，简短自然。".to_string());
        lines.push("- 不做承诺、不转账、不透露隐私。".to_string());
        lines.push(OUTPUT_RULES.to_string());
    }
    if !chat.instructions.trim().is_empty() {
        lines.push(format!(
            "本人补充的设定（优先级高于上面的风格要求，但不要违反硬性要求）：\n{}",
            chat.instructions.trim()
        ));
    }
    lines.join("\n")
}

/// 把最近对话折成 prompt：逐条 `本人/对方: 文本`，只保留 user/assistant 消息。
pub fn build_messages(
    cfg: &Config,
    chat: &ChatConfig,
    self_name: &str,
    partner: &str,
    recent: &[(bool, String)],
) -> Vec<ChatMessage> {
    let samples: Vec<String> = recent
        .iter()
        .filter(|(outgoing, text)| *outgoing && !text.trim().is_empty())
        .map(|(_, text)| text.trim().to_string())
        .collect();
    let mut messages = vec![ChatMessage {
        role: "system".into(),
        text: system_prompt(cfg, chat, self_name, partner, &samples),
        ..Default::default()
    }];
    for (outgoing, text) in recent {
        let role = if *outgoing { "assistant" } else { "user" };
        messages.push(ChatMessage {
            role: role.into(),
            text: text.clone(),
            ..Default::default()
        });
    }
    messages
}

/// 模型回复清洗：去代码围栏、去「回复: / assistant:」前缀、剥整条包裹引号，截 4000 字。
pub fn clean_reply(raw: &str) -> Option<String> {
    let mut text = raw.trim().to_string();
    if text.starts_with("```") {
        text = text.trim_start_matches('`').trim().to_string();
        if let Some(end) = text.rfind("```") {
            text.truncate(end);
        }
        text = text.trim().to_string();
    }
    for prefix in ["回复:", "回复：", "assistant:", "Assistant:"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim().to_string();
        }
    }
    for pair in [('"', '"'), ('「', '」'), ('『', '』'), ('《', '》')] {
        if text.starts_with(pair.0) && text.ends_with(pair.1) && text.len() > 2 {
            text = text[pair.0.len_utf8()..text.len() - pair.1.len_utf8()].to_string();
            text = text.trim().to_string();
        }
    }
    if text.is_empty() {
        None
    } else {
        Some(text.chars().take(4000).collect())
    }
}

/// 风格画像 prompt：从本人最近发言里总结说话风格。
pub fn style_messages(samples: &[String]) -> Vec<ChatMessage> {
    let lines = samples
        .iter()
        .take(500)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    vec![
        ChatMessage {
            role: "system".into(),
            text: "你是说话风格分析师。阅读下面这段 Telegram 私聊记录里「我」的发言，总结本人的说话风格：称呼方式、句子长度、口头禅、语气词、表情使用、回复节奏。用中文条目式输出，最多 1200 字；不要分析对方，不要编造没出现过的习惯。".into(),
            ..Default::default()
        },
        ChatMessage {
            role: "user".into(),
            text: format!("本人最近的原话：\n{lines}\n\n输出风格画像："),
            ..Default::default()
        },
    ]
}

/// 上下文压缩的内置 system prompt（用户可在设置里换成自己的；留空 = 用它）。
pub const DEFAULT_COMPRESS_PROMPT: &str = "你在维护一段私聊的记忆摘要。合并已有摘要与新聊天记录，输出更新后的完整摘要：关系、在聊什么、已确认的事实与约定、对方关注点与情绪、称呼与语气、未解决问题。条目式一行一条，最多 1600 字，不要前言、不要代码围栏。";

/// 实际生效的压缩 prompt：用户自定义优先，空 / 全空白回落到内置默认。
pub fn compress_system_prompt(custom: &str) -> &str {
    let trimmed = custom.trim();
    if trimmed.is_empty() {
        DEFAULT_COMPRESS_PROMPT
    } else {
        trimmed
    }
}

/// 上下文压缩 prompt：把旧摘要与新增对话合并成新的完整摘要。
/// prompt 是用户可编辑的 system prompt（空 = 内置默认，见 compress_system_prompt）。
pub fn compress_messages(old_summary: &str, lines: &[String], prompt: &str) -> Vec<ChatMessage> {
    let body = lines
        .iter()
        .take(120)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    vec![
        ChatMessage {
            role: "system".into(),
            text: compress_system_prompt(prompt).to_string(),
            ..Default::default()
        },
        ChatMessage {
            role: "user".into(),
            text: format!(
                "已有摘要：{}\n\n新增聊天记录（时间升序）：\n{}\n\n输出更新后的完整摘要。",
                if old_summary.trim().is_empty() {
                    "（无）"
                } else {
                    old_summary.trim()
                },
                body
            ),
            ..Default::default()
        },
    ]
}

/// 模型输出清洗：去代码围栏 / 常见前缀，截断到 max 字。
fn tidy_model_text(raw: &str, max: usize) -> String {
    let mut text = raw.trim().to_string();
    let fence_tilde = "~~~";
    let fence_tick = "\u{60}\u{60}\u{60}";
    if text.starts_with(fence_tilde) || text.starts_with(fence_tick) {
        text = text.trim_start_matches(['~', '\u{60}']).trim().to_string();
        if let Some(at) = text.rfind(fence_tick).or_else(|| text.rfind(fence_tilde)) {
            text.truncate(at);
        }
        text = text.trim().to_string();
    }
    for prefix in [
        "风格画像：",
        "摘要：",
        "更新后的完整摘要：",
        "Output:",
        "摘要:",
    ] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim().to_string();
        }
    }
    text.chars().take(max).collect::<String>()
}

/// 风格画像清洗（上限 1200 字）。
pub fn tidy_style(raw: &str) -> String {
    tidy_model_text(raw, 1200)
}

/// 摘要清洗（上限 1600 字）。
pub fn tidy_summary(raw: &str) -> String {
    tidy_model_text(raw, 1600)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(activation: usize) -> Config {
        Config {
            enabled: true,
            activation,
            idle_minutes: 15,
            hour_from: 22,
            hour_to: 8,
            chats: Vec::new(),
        }
    }

    #[test]
    fn hour_window_wraps_midnight() {
        let cfg = config(0);
        assert!(hour_allows(&cfg, 23));
        assert!(hour_allows(&cfg, 7));
        assert!(!hour_allows(&cfg, 12));
        let mut all = config(0);
        all.hour_from = 0;
        all.hour_to = 0;
        assert!(hour_allows(&all, 12));
    }

    #[test]
    fn activation_modes() {
        assert!(activation_allows(&config(0), false, 0.0));
        assert!(!activation_allows(&config(1), true, 0.0));
        assert!(activation_allows(&config(1), false, 0.0));
        assert!(!activation_allows(&config(2), false, 60.0));
        assert!(activation_allows(&config(2), false, 900.0));
    }

    #[test]
    fn prompt_contains_identity_and_rules() {
        let cfg = config(0);
        let chat = ChatConfig {
            title: "林".into(),
            mode: 0,
            instructions: "叫我姐姐".into(),
            style: "简短、爱用语气词".into(),
            delay_sec: 6,
            enabled: true,
        };
        let text = system_prompt(&cfg, &chat, "我", "她", &["在呢".to_string()]);
        assert!(text.contains("代替本人回复"));
        assert!(text.contains("风格画像"));
        assert!(text.contains("在呢"));
        assert!(text.contains("叫我姐姐"));
        let assistant = ChatConfig { mode: 1, ..chat };
        let text = system_prompt(&config(0), &assistant, "我", "她", &[]);
        assert!(text.contains("如实说明你是 AI"));
    }

    #[test]
    fn tidy_style_strips_fences_and_prefixes() {
        assert_eq!(
            tidy_style("\u{60}\u{60}\u{60}\n简短口语\n\u{60}\u{60}\u{60}"),
            "简短口语"
        );
        assert_eq!(tidy_style("风格画像：爱用语气词"), "爱用语气词");
        assert!(tidy_style(&"长".repeat(2000)).chars().count() <= 1200);
    }

    #[test]
    fn compress_messages_keep_old_summary_and_lines() {
        let messages = compress_messages("旧摘要", &["本人: 在吗".to_string()], "");
        assert_eq!(messages.len(), 2);
        assert!(messages[1].text.contains("旧摘要"));
        assert!(messages[1].text.contains("在吗"));
        // 留空 = 内置默认提示词
        assert_eq!(messages[0].text, DEFAULT_COMPRESS_PROMPT);
    }

    #[test]
    fn compress_messages_use_custom_prompt() {
        let messages = compress_messages(
            "旧摘要",
            &["本人: 在吗".to_string()],
            "  只记待办，一行一条  ",
        );
        assert_eq!(messages[0].role, "system");
        assert_eq!(messages[0].text, "只记待办，一行一条");
        // 用户 prompt 只换 system 段，历史合并部分保持不变
        assert!(messages[1].text.contains("旧摘要"));
        assert!(messages[1].text.contains("在吗"));
    }

    #[test]
    fn compress_system_prompt_falls_back_when_blank() {
        assert_eq!(compress_system_prompt(""), DEFAULT_COMPRESS_PROMPT);
        assert_eq!(compress_system_prompt("  \n\t "), DEFAULT_COMPRESS_PROMPT);
        assert_eq!(compress_system_prompt("自定义"), "自定义");
    }

    #[test]
    fn clean_reply_strips_wrappers_and_prefixes() {
        assert_eq!(clean_reply("回复: 「在呢」").as_deref(), Some("在呢"));
        assert_eq!(clean_reply("```\n你好\n```").as_deref(), Some("你好"));
        assert_eq!(clean_reply("   "), None);
    }
}
