//! 输入条曲别针的附件菜单与附件托盘（纯 UI 层）。
//!
//! - 附件菜单：曲别针按钮 + 「图片和视频 / 文件 / 音乐 / 清单 / 投票 / 名片 / 位置」七项面板；
//! - 附件托盘：已选附件缩略图行，由 `tray.rs` 提供。
//!
//! 分层（AGENTS.md §5.1）：本目录只画界面并返回动作枚举，不碰 App / TDLib / 文件对话框：
//! - `menu`：附件菜单（按钮展开态 + 面板 + 定位 + 动作）；
//! - `tray`：附件托盘（缩略图 + 删除 + 发送批次）。
//!
//! 状态由 App 侧的 ComposerState 持有，每帧按引用传给这里的 `button` / `panel`。

pub mod menu;
pub mod tray;

pub use menu::{AttachMenuAction, AttachMenuData, AttachMenuState};
pub use tray::{TrayAction, TrayData, TrayState};

#[cfg(test)]
mod tests;
