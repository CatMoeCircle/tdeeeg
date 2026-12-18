//! 设置二级页：网络和代理 / 翻译 / 高级（系统）/ 开发者选项。
//!
//! 每个可交互选项都在页内实现，弹窗用行内展开表单 / 页内小节。
//! 代理与 TDLib 调试动作通过 SettingsCommand 提交给 App；第三方翻译接口仍未接入。
//!
//! 本模块按职责拆成子模块（本文件只留模块声明与对外重导出）：
//! `common` 共享固定色与局部小组件 / `proxy` 网络和代理页 / `translate` 翻译页 /
//! `advanced` 高级（系统）页 / `dev_kit` 开发者页控件 / `developer` 开发者选项页。

mod advanced;
mod common;
// 开发者选项：只在 debug 构建编译（H8）。release 包里既没有页面，也没有它的控件。
#[cfg(debug_assertions)]
mod dev_kit;
#[cfg(debug_assertions)]
mod developer;
mod proxy;
mod translate;

pub use advanced::{
    advanced_dialog_open, advanced_page, dismiss_advanced_dialog, AdvancedAccount,
};
#[cfg(debug_assertions)]
pub use developer::developer_page;
pub use proxy::proxy_page;
pub use translate::translate_page;
