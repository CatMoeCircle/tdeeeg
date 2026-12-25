//! 已完成下载文件的登记表：`TDLib file_id -> 本地路径`。
//!
//! 为什么需要这张表：
//! - `store::message` 只在消息到达时解析一次。TDLib 的 `updateFile` 不会重写消息里的
//!   `file.local`，所以「消息到达时还没下载完、之后才下载完」的视频/动图在
//!   `MediaContent.local_path` 里永远是 `None`，查看器每次打开都会重新走一遍流式下载。
//! - 查看器打开 / 播放中先查这里：命中就直接播本地文件（`OpenSpec::Local`），不再建流。
//!
//! 只登记「下载完成 + path 非空」的文件：下载中的文件也有 path（它是前缀数据的落盘点），
//! 读它只会拿到半截视频，FFmpeg 会直接报错，而且错误会被缓存成「这个文件打不开」。
//!
//! 接线：`app/updates.rs` 的 `updateFile` / `file` 分支调用 [`note_file`]，由 lead 统一接。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// file_id -> 已完成的本地路径。
///
/// `HashMap::new()` 不是 const fn，所以用 `OnceLock` 而不是
/// `static Mutex::new(HashMap::new())`（`file_stream` 的 `Vec` 队列可以直接 const 化）。
fn table() -> &'static Mutex<HashMap<i32, PathBuf>> {
    static TABLE: OnceLock<Mutex<HashMap<i32, PathBuf>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 登记一个已下载完成的文件。`file_id <= 0` 或路径为空时忽略（调用方不必先判断）。
pub fn note(file_id: i32, path: impl AsRef<Path>) {
    if file_id <= 0 {
        return;
    }
    let path = path.as_ref();
    if path.as_os_str().is_empty() {
        return;
    }
    if let Ok(mut files) = table().lock() {
        files.insert(file_id, path.to_path_buf());
    }
}

/// 直接吃一条 TDLib `file` 对象（`updateFile.file`，或 `file` 回复本身）。
///
/// 返回是否真的登记了（下载中 / 没有路径 / 没有 id 都是 `false`），方便调用方打日志。
pub fn note_file(file: &serde_json::Value) -> bool {
    let Some(file_id) = super::models::int_field(file, "id") else {
        return false;
    };
    let Some(path) = super::models::local_path_from_file(file) else {
        return false;
    };
    note(file_id as i32, path);
    true
}

/// 正在下载 / 待下载文件的「种类 + 体积」登记表：闸门据此判断自动下载是否放行。
///
/// 只登记**整份媒体**（原图 / 视频 / 动图 / 文档 / 音频）——缩略图、头像、贴纸封面
/// 这类小文件不进表，闸门对未登记的 file_id 一律放行。
fn kinds() -> &'static Mutex<HashMap<i32, (crate::settings::auto_download::AutoMediaKind, i64)>> {
    static KINDS: OnceLock<
        Mutex<HashMap<i32, (crate::settings::auto_download::AutoMediaKind, i64)>>,
    > = OnceLock::new();
    KINDS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 登记一份整份媒体的种类与体积（`size <= 0` 表示未知）。
pub fn note_kind(file_id: i32, kind: crate::settings::auto_download::AutoMediaKind, size: i64) {
    if file_id <= 0 {
        return;
    }
    if let Ok(mut kinds) = kinds().lock() {
        kinds.insert(file_id, (kind, size));
    }
}

/// 查询某个 file_id 的媒体种类与体积。
pub fn kind_of(file_id: i32) -> Option<(crate::settings::auto_download::AutoMediaKind, i64)> {
    if file_id <= 0 {
        return None;
    }
    kinds().lock().ok()?.get(&file_id).copied()
}

/// 查询已完成下载的本地路径。
pub fn get(file_id: i32) -> Option<PathBuf> {
    if file_id <= 0 {
        return None;
    }
    table().lock().ok()?.get(&file_id).cloned()
}

/// 取已经落盘、仍存在于磁盘上的本地文件。
///
/// 消息快照里的 `local_path` 可能是旧路径（TDLib 清缓存 / 换账户后已失效），
/// 登记表也可能留着上次下载的旧条目；两条来源都要求 `is_file()`，
/// 以免把半截文件或已经不存在的路径交给播放器、打开器或另存流程。
pub fn resolve_local(file_id: i32, explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit.filter(|path| path.is_file()) {
        return Some(path.to_path_buf());
    }
    if file_id > 0 {
        return get(file_id).filter(|path| path.is_file());
    }
    None
}

/// 清空（切换账户 / 重建 TDLib 客户端时调用）。
pub fn clear() {
    if let Ok(mut files) = table().lock() {
        files.clear();
    }
}
