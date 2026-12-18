//! 文件夹 / 数据和存储（下载偏好 + 存储使用详情）/ 设备 设置页。
//!
//! 由 settings_storage 独占维护；不要在其他模块里重复实现这 5 个页面。
//! 选项全部落在 egui 页内（无浮动弹窗）。
//! 服务端动作通过 SettingsCommand 提交给 App；页面不再本地伪造成功。
//!
//! 模块对外路径为 `crate::ui::pages::settings_storage`；本文件挂载子模块并重导出页面函数。
//! 子模块：common 共享常量与绘制小部件 / folder 文件夹列表页 / folder_edit 编辑文件夹页 /
//! download 数据和存储（下载偏好）页 / storage 存储使用详情页 / devices 设备页。

mod common;
mod devices;
mod download;
mod folder;
mod folder_edit;
mod storage;

pub use devices::devices_page;
pub use download::download_page;
pub use folder::folders_page;
pub use folder_edit::{
    dismiss_folder_edit_overlay, folder_edit_overlay_open, folder_edit_page,
};
pub use storage::storage_detail_page;
