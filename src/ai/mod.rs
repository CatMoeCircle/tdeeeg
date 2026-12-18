//! AI 能力：三协议 LLM 客户端、agent 工具循环、会话记录、接管与翻译。

pub mod engine;
pub mod engine_tools;
pub mod host;
pub mod mcp;
pub mod prompts;
pub mod protocol;
pub mod secrets;
pub mod skills;
pub mod store;
pub mod takeover;
pub mod tools;

pub use protocol::{ChatMessage, ChatReply, ChatStreamEvent, ChatToolCall, ChatUsage};

/// 出站 AI 请求的 User-Agent（不含用户 id / 会话 id / 机器信息）。
pub fn user_agent() -> String {
    format!(
        "tdeeeg/{} (+https://github.com/CatMoeCircle/tdeeeg)",
        env!("CARGO_PKG_VERSION")
    )
}
