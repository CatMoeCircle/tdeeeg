//! 文件选择对话框。
//!
//! 桌面（Windows / Linux / macOS）直接用 `rfd` 的原生对话框，[`FileDialog::pick_file`] /
//! [`FileDialog::pick_files`] 同步返回选中的路径（阻塞直到用户关闭对话框）。
//!
//! Android 上 rfd 没有后端，选文件走 SAF：`TdeeegActivity.pickFiles` 拉起系统文档选择器，
//! 系统返回 `content://` URI 后在后台线程复制到
//! `<cacheDir>/picked_files/batch-…/item-N/<文件名>`，再经 JNI 回调 `nativeOnFilesPicked`
//! 把暂存路径交给这里。整条链路不阻塞 UI 线程：`pick_*` 立即返回 [`PickFile::Pending`] /
//! [`PickFiles::Pending`]，结果进入队列，App 每帧用 [`take_pick_results`] 取走并按
//! [`PickPurpose`] 分发（桌面同步路径不经过这个队列）。
//!
//! Android 的目录选择 / 另存为不在这里：另存为走 `app_lifecycle::save_to_android_downloads`
//! （复制到公共下载目录），登录设置里的「选择文件夹」在 Android 上不显示。

use std::path::PathBuf;

use crate::data::poll_media::PollMediaTarget;
use crate::ui::overlays::p0::PollMediaPick;

/// 选文件的目的地：Android 结果异步回来时，App 靠它把路径送回对应业务。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickPurpose {
    /// 输入框曲别针「图片和视频」。
    ComposerPhoto,
    /// 输入框曲别针「文件」（按文档发送）。
    ComposerFile,
    /// 输入框曲别针「音乐」。
    ComposerMusic,
    /// 投票 / 清单弹窗里的本地图片、视频或音乐。
    PollMedia {
        target: PollMediaTarget,
        kind: PollMediaPick,
    },
    /// 附件托盘的「添加封面」。
    AttachmentCover { index: usize },
    /// 社区头像。
    CommunityPhoto,
    /// 群组 / 频道头像。
    GroupEditPhoto,
    /// 设置页个人资料头像。
    ProfilePhoto,
    /// 壁纸页「添加本地壁纸」（同时进已保存列表）。
    SavedWallpaper,
    /// 壁纸页当前壁纸选择。
    CurrentWallpaper { for_dark: bool },
    /// 聊天内 AI 输入框的图片附件。
    AiImages,
    /// 开发者选项导入配置文件（仅桌面同步路径会用到）。
    SettingsImportConfig,
    /// 设置 → AI → 导入技能 Markdown（仅桌面；Android 走 app_lifecycle 的 SAF 流程）。
    SkillFiles,
    /// 音乐播放器「另存为」（仅桌面；Android 复制到公共下载目录）。
    SaveMusicAs,
    /// 登录设置「选择数据目录」（仅桌面；Android 不显示该项）。
    PickDataFolder,
}

/// 单选文件的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickFile {
    Picked(PathBuf),
    Cancelled,
    /// Android：系统选择器已拉起，结果稍后由 `take_pick_results` 送回。
    Pending,
}

/// 多选文件的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickFiles {
    Picked(Vec<PathBuf>),
    Cancelled,
    /// Android：系统选择器已拉起，结果稍后由 `take_pick_results` 送回。
    Pending,
}

/// Android：一次系统文件选择的结果（`paths` 是 cacheDir 里的暂存文件，会话内保留）。
#[cfg(target_os = "android")]
#[derive(Debug)]
pub struct PickResult {
    pub purpose: PickPurpose,
    pub paths: Vec<PathBuf>,
    /// Kotlin 侧复制失败的文件数（其余成功的仍在 `paths` 里）。
    pub failed: usize,
    /// 空 = 正常 / 用户取消；否则是错误码（no_activity / launch_failed / read_failed / …）。
    pub error: String,
}

/// Android：取走已完成的文件选择结果（一次性，UI 线程每帧调用）。
#[cfg(target_os = "android")]
pub fn take_pick_results() -> Vec<PickResult> {
    android::take_results()
}

#[cfg(not(target_os = "android"))]
mod desktop {
    use std::path::{Path, PathBuf};

    use super::{PickFile, PickFiles, PickPurpose};

    /// 桌面文件对话框：`rfd` 的薄包装，统一返回 [`PickFile`] / [`PickFiles`]。
    pub struct FileDialog {
        inner: rfd::FileDialog,
    }

    impl FileDialog {
        /// `purpose` 只在 Android 异步分发时使用，桌面同步返回不关心。
        pub fn new(_purpose: PickPurpose) -> Self {
            Self {
                inner: rfd::FileDialog::new(),
            }
        }

        pub fn set_title<S: Into<String>>(mut self, title: S) -> Self {
            self.inner = self.inner.set_title(title);
            self
        }

        pub fn set_directory<P: AsRef<Path>>(mut self, directory: P) -> Self {
            self.inner = self.inner.set_directory(directory);
            self
        }

        pub fn set_file_name<S: Into<String>>(mut self, name: S) -> Self {
            self.inner = self.inner.set_file_name(name);
            self
        }

        pub fn add_filter<S: Into<String>>(mut self, name: S, extensions: &[&str]) -> Self {
            self.inner = self.inner.add_filter(name, extensions);
            self
        }

        pub fn pick_file(self) -> PickFile {
            match self.inner.pick_file() {
                Some(path) => PickFile::Picked(path),
                None => PickFile::Cancelled,
            }
        }

        pub fn pick_files(self) -> PickFiles {
            match self.inner.pick_files() {
                Some(paths) => PickFiles::Picked(paths),
                None => PickFiles::Cancelled,
            }
        }

        pub fn pick_folder(self) -> Option<PathBuf> {
            self.inner.pick_folder()
        }

        pub fn save_file(self) -> Option<PathBuf> {
            self.inner.save_file()
        }
    }
}

#[cfg(not(target_os = "android"))]
pub use desktop::FileDialog;

#[cfg(target_os = "android")]
mod android {
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use super::{PickFile, PickFiles, PickPurpose, PickResult};

    const BUSY_KEY: &str = "own.settings-misc.choosing_files";
    const PICKER_FAILED_KEY: &str = "own.settings-misc.couldn_t_open_the_file_picker";

    struct PickState {
        busy: bool,
        purpose: Option<PickPurpose>,
        results: VecDeque<PickResult>,
    }

    static STATE: Mutex<PickState> = Mutex::new(PickState {
        busy: false,
        purpose: None,
        results: VecDeque::new(),
    });

    fn lock_state() -> std::sync::MutexGuard<'static, PickState> {
        STATE.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    /// Android SAF 版选择器：只收集扩展名（映射成 MIME 类型），不保留标题 / 目录等桌面参数。
    pub struct FileDialog {
        purpose: PickPurpose,
        extensions: Vec<String>,
    }

    impl FileDialog {
        pub fn new(purpose: PickPurpose) -> Self {
            Self {
                purpose,
                extensions: Vec::new(),
            }
        }

        /// 系统文档选择器没有标题参数，保持与桌面 builder 链兼容。
        pub fn set_title<S: Into<String>>(self, _title: S) -> Self {
            self
        }

        /// Android 选择器不支持指定起始目录。
        pub fn set_directory<P: AsRef<std::path::Path>>(self, _directory: P) -> Self {
            self
        }

        /// 系统保存对话框不在这里（另存为走公共下载目录）。
        pub fn set_file_name<S: Into<String>>(self, _name: S) -> Self {
            self
        }

        /// 记录扩展名；过滤名称不进系统选择器，只用来推导 MIME 类型。
        pub fn add_filter<S: Into<String>>(mut self, _name: S, extensions: &[&str]) -> Self {
            self.extensions
                .extend(extensions.iter().map(|ext| ext.to_ascii_lowercase()));
            self
        }

        /// 把 builder 的扩展名过滤换算成 SAF 的 MIME 类型：全图片 → `image/*`，
        /// 图片 + 视频 → 两个 `EXTRA_MIME_TYPES`，无过滤 / 含未知扩展名 → `*/*`。
        fn mime_types(&self) -> Vec<&'static str> {
            if self.extensions.is_empty() {
                return vec!["*/*"];
            }
            let (mut image, mut video, mut audio, mut other) = (false, false, false, false);
            for ext in &self.extensions {
                match ext.as_str() {
                    "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "heic" | "heif" => {
                        image = true
                    }
                    "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "mpeg" | "mpg" | "wmv"
                    | "flv" | "3gp" | "ogv" => video = true,
                    "mp3" | "m4a" | "aac" | "ogg" | "opus" | "flac" | "wav" | "wma" | "amr" => {
                        audio = true
                    }
                    _ => other = true,
                }
            }
            if other {
                return vec!["*/*"];
            }
            let mut mimes = Vec::new();
            if image {
                mimes.push("image/*");
            }
            if video {
                mimes.push("video/*");
            }
            if audio {
                mimes.push("audio/*");
            }
            if mimes.is_empty() {
                mimes.push("*/*");
            }
            mimes
        }

        fn launch(self, multiple: bool) -> bool {
            let mimes: Vec<String> = self.mime_types().into_iter().map(str::to_string).collect();
            let spec = serde_json::json!({
                "mimeTypes": mimes,
                "allowMultiple": multiple,
            })
            .to_string();
            {
                let mut state = lock_state();
                if state.busy {
                    drop(state);
                    crate::ui::components::toast::info(crate::i18n::tr_owned(BUSY_KEY));
                    return false;
                }
                state.busy = true;
                state.purpose = Some(self.purpose);
            }
            let launched = match crate::app_lifecycle::pick_android_files(&spec) {
                Ok(started) => started,
                Err(error) => {
                    eprintln!("[filedlg] 拉起系统文件选择器失败：{error}");
                    false
                }
            };
            if launched {
                return true;
            }
            {
                let mut state = lock_state();
                state.busy = false;
                state.purpose = None;
            }
            eprintln!("[filedlg] 系统文件选择器不可用（no_activity）");
            crate::ui::components::toast::error(crate::i18n::tr_owned(PICKER_FAILED_KEY));
            false
        }

        pub fn pick_file(self) -> PickFile {
            if self.launch(false) {
                PickFile::Pending
            } else {
                PickFile::Cancelled
            }
        }

        pub fn pick_files(self) -> PickFiles {
            if self.launch(true) {
                PickFiles::Pending
            } else {
                PickFiles::Cancelled
            }
        }
    }

    /// Kotlin 回调：一次 SAF 选择完成（路径已复制到 cacheDir）。
    pub(super) fn finish_pick(paths: Vec<PathBuf>, failed: usize, error: String) {
        let mut state = lock_state();
        state.busy = false;
        let Some(purpose) = state.purpose.take() else {
            eprintln!("[filedlg] 收到无主的文件选择结果（忽略）");
            return;
        };
        state.results.push_back(PickResult {
            purpose,
            paths,
            failed,
            error,
        });
    }

    pub(super) fn take_results() -> Vec<PickResult> {
        let mut state = lock_state();
        state.results.drain(..).collect()
    }
}

#[cfg(target_os = "android")]
pub use android::FileDialog;

/// Kotlin `TdeeegActivity.nativeOnFilesPicked`：SAF 选择结果回传。
///
/// `paths_json` 是 JSON 字符串数组（cacheDir 里的暂存文件绝对路径）；`failed` 是读取失败
/// 的文件数；`error` 为空表示正常（空路径 = 用户取消）。
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_catmoecircle_tdeeeg_TdeeegActivity_nativeOnFilesPicked(
    env: *mut core::ffi::c_void,
    _this: *mut core::ffi::c_void,
    paths_json: jni_sys::jstring,
    failed: jni_sys::jint,
    error: jni_sys::jstring,
) {
    let paths_text =
        unsafe { crate::app_lifecycle::android_jni_string(env, paths_json) }.unwrap_or_default();
    let paths: Vec<PathBuf> = serde_json::from_str::<Vec<String>>(&paths_text)
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let error = unsafe { crate::app_lifecycle::android_jni_string(env, error) }.unwrap_or_default();
    android::finish_pick(paths, failed.max(0) as usize, error);
    crate::app_lifecycle::wake_ui();
}
