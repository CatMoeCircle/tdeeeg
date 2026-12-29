//! 主对话列表：搜索栏 / 分组标签 / 归档入口 / 完整会话行。
//!
//! 行高、头像、标题徽标、置顶胶囊、未读角标、预览行（px → pt 直接对应）。
//! 外观设置（分组样式 / 头像圆角 / 99+ / 分组图标 / 发送者迷你头像）通过 &Settings 传入。
//!
//! 模块按职责拆分，对外路径为 `crate::ui::pages::chat_list`：
//! `metrics` 行高与文本度量 / `row` 会话行与归档行 / `folder_bar` 搜索栏与分组标签栏 /
//! `swipe` 触屏左右滑动切分组 / `scroll_switch` 滚到边继续滚动切分组 /
//! `context_menu` 右键菜单。

mod archive_reveal;
mod context_menu;
mod folder_bar;
mod metrics;
mod row;
mod scroll_switch;
mod swipe;

pub use crate::data::chat_list::{default_tabs, main_tab, tabs_from_tdlib, FolderTab};
pub use crate::data::text::{FolderKind, FolderSource};
/// 分组栏高亮条当前应该画在哪里（实现在 [`Highlight`](crate::ui::components::folder_bar::Highlight)）。
pub use crate::ui::components::folder_bar::Highlight as FolderHighlight;

pub use archive_reveal::ArchiveReveal;
pub use context_menu::{
    chat_context_menu_open, chat_menu_items, close_chat_context_menu, show_chat_context_menu,
    ChatListMenuAction, ChatListMenuInput, ChatMenuEntry, ChatMenuItemSpec,
};
pub use folder_bar::{folder_tabs, search_bar};
pub use metrics::{ARCHIVE_ROW_H, ROW_H};
pub use row::{
    archive_row, archive_row_ex, avatar_radius_for, chat_row, empty_hint, paint_avatar,
    paint_avatar_prompts, paint_avatar_unread, row_avatar_rect, take_read_prompt_request,
    ChatReadPrompt,
};
pub use scroll_switch::{
    scroll_switch_popup, ScrollFolderSwitch, ScrollSwitchUpdate, ScrollSwitchVisual,
};
pub use swipe::{FolderPageSlide, FolderSwipe};
