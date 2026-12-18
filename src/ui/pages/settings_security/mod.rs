//! 设置二级页：通知和声音 / 隐私和安全（1）。
//!
//! 弹窗在这里用 egui::Modal 实现；草稿读写 Settings，服务端动作通过 SettingsCommand 交给 App。
//!
//! 颜色一律走 theme::*；预览卡的绿色渐变与 emerald chip 是 固定稿样式（非主题色）
//! 单独作为本文件常量；图标用 icons::*（Ban / TimerReset / Mail 在图标集中没有等价项
//! 分别用 ShieldAlert / RotateCcw / MailOpen 代替）。
//!
//! 本模块按职责拆成子模块（mod.rs 只留模块声明与对外重导出）：
//! widgets 共享绘制工具与控件 / notifications 通知和声音页 / privacy 隐私和安全页 / dialogs 隐私相关弹窗。

mod dialogs;
mod notifications;
mod privacy;
mod widgets;

pub use notifications::notifications_page;
pub use privacy::privacy_page;
