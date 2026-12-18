//! 客户端内存状态；各模块职责见 `AGENTS.md` §2。

pub mod attachment;
pub mod chat_background;
pub mod chats;
pub mod community;
pub mod draft_format;
pub mod media_files;
pub mod member_tags;
pub mod membership;
pub mod message;
#[cfg(any(feature = "demo", test))]
pub mod mock;
// 示例数据，UI 接线前不会全部被读取
// demo = 示例数据构建；test = 单元测试仍需要固定的样例会话/消息。
#[cfg(any(feature = "demo", test))]
pub mod mock_topics;
pub mod models;
pub mod permissions;
pub mod profile;
pub mod rich;
pub mod service_photo;
pub mod service_text;
pub mod stories;
pub mod summary;
pub mod topics;
