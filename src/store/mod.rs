//! 客户端内存状态；各模块职责见 `AGENTS.md` §3。

pub mod attachment;
pub mod bot_commands;
pub mod chat_background;
pub mod chats;
pub mod community;
pub mod draft;
pub mod draft_format;
pub mod media_files;
pub mod member_tags;
pub mod membership;
pub mod message;
#[cfg(feature = "demo")]
pub mod mock;
// 示例数据，仅 demo 构建编译（UI 接线前不会被全部读取）。
#[cfg(feature = "demo")]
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
pub mod wallpaper_file;
