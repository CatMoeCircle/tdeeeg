//! AI 助手设置页 + 三个二级页（对话 / 工具 / 接管）。
//!
//! 每一节的可交互选项都做出来，用行内展开面板
//! （展开状态放在 settings.ai_extra 的扩展字段里）。
//!
//! 生产构建不灌入演示列表；供应商配置与偏好可本地保存。
//! AI 运行时（三协议对话 / 工具 / 会话 / 接管 / 翻译）已接入；本页只收集配置与触发动作。

// 本模块按职责拆成子模块，mod.rs 只留模块声明与对外重导出：
// types 常量与共享绘制小工具 / page 主页 / providers 供应商 / models 模型面板 /
// conversations 会话页 / tools 工具页 / takeover 接管页 / takeover_card 接管卡片。

mod conversations;
mod mcp;
mod models;
mod page;
mod providers;
mod skills;
mod takeover;
mod takeover_card;
mod tools;
mod types;

pub use conversations::ai_conversations_page;
pub use page::ai_page;
pub use takeover::{ai_takeover_page, TakeoverAvatar, TakeoverAvatars};
pub use tools::ai_tools_page;
