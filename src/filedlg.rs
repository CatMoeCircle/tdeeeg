//! 文件选择对话框。
//!
//! 桌面（Windows / Linux / macOS）直接用 `rfd` 的原生对话框；Android 上 rfd 没有后端
//! （选文件要走 SAF，还没接），这里给一个同名 builder 桩，所有 `pick_*` / `save_file`
//! 返回 `None`。调用点本来就按「用户取消」处理返回值（V3），所以行为退化成
//! 「点了没反应」，不会崩、也不会假成功。

#[cfg(not(target_os = "android"))]
pub use rfd::FileDialog;

/// Android 侧的最小替身：只保留本项目用到的链式方法与返回值类型。
#[cfg(target_os = "android")]
mod android {
    use std::path::{Path, PathBuf};

    pub struct FileDialog {
        title: Option<String>,
        directory: Option<PathBuf>,
        file_name: Option<String>,
        filters: Vec<(String, Vec<String>)>,
    }

    impl FileDialog {
        pub fn new() -> Self {
            Self {
                title: None,
                directory: None,
                file_name: None,
                filters: Vec::new(),
            }
        }

        /// 对齐 `rfd::FileDialog::set_title`。
        pub fn set_title<S: Into<String>>(mut self, title: S) -> Self {
            self.title = Some(title.into());
            self
        }

        /// 对齐 `rfd::FileDialog::set_directory`。
        pub fn set_directory<P: AsRef<Path>>(mut self, directory: P) -> Self {
            self.directory = Some(directory.as_ref().to_path_buf());
            self
        }

        /// 对齐 `rfd::FileDialog::set_file_name`。
        pub fn set_file_name<S: Into<String>>(mut self, name: S) -> Self {
            self.file_name = Some(name.into());
            self
        }

        /// 对齐 `rfd::FileDialog::add_filter`。
        pub fn add_filter<S: Into<String>>(mut self, name: S, extensions: &[&str]) -> Self {
            self.filters.push((
                name.into(),
                extensions.iter().map(|ext| (*ext).to_string()).collect(),
            ));
            self
        }

        /// Android 上恒为「用户取消了」。
        pub fn pick_file(self) -> Option<PathBuf> {
            None
        }

        /// Android 上恒为「用户取消了」。
        pub fn pick_files(self) -> Option<Vec<PathBuf>> {
            None
        }

        /// Android 上恒为「用户取消了」。
        pub fn pick_folder(self) -> Option<PathBuf> {
            None
        }

        /// Android 上恒为「用户取消了」。
        pub fn save_file(self) -> Option<PathBuf> {
            None
        }
    }
}

#[cfg(target_os = "android")]
pub use android::FileDialog;
