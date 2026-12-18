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

/// 清空（账户切换 / 重建 TDLib 客户端时调用；目前由测试与退出清理使用）。
pub fn clear() {
    if let Ok(mut files) = table().lock() {
        files.clear();
    }
}

/// 当前登记数量（诊断用）。
pub fn len() -> usize {
    table().lock().map(|files| files.len()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 这些用例共用一张全局表：串行执行，避免某个用例的 `clear()` 把别人的登记清掉。
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn file(id: i64, path: &str, completed: bool) -> serde_json::Value {
        json!({
            "@type": "file",
            "id": id,
            "size": 1024,
            "local": {
                "@type": "localFile",
                "path": path,
                "downloaded_size": if completed { 1024 } else { 128 },
                "is_downloading_completed": completed
            }
        })
    }

    #[test]
    fn notes_completed_file_and_reads_it_back() {
        let _guard = TEST_LOCK.lock().unwrap();
        clear();
        assert!(note_file(&file(7, "C:/tdeeeg/7.mp4", true)));
        assert_eq!(get(7).as_deref(), Some(Path::new("C:/tdeeeg/7.mp4")));
    }

    #[test]
    fn ignores_downloading_and_empty_paths() {
        let _guard = TEST_LOCK.lock().unwrap();
        clear();
        assert!(!note_file(&file(8, "C:/tdeeeg/8.mp4", false)));
        assert!(!note_file(&file(9, "", true)));
        assert_eq!(get(8), None);
        assert_eq!(get(9), None);
        // 已经登记过的完成项，不会被后面「下载中」的同 id 更新抹掉。
        assert!(note_file(&file(10, "C:/tdeeeg/10.mp4", true)));
        assert!(!note_file(&file(10, "", false)));
        assert_eq!(get(10).as_deref(), Some(Path::new("C:/tdeeeg/10.mp4")));
    }

    #[test]
    fn note_ignores_invalid_ids() {
        let _guard = TEST_LOCK.lock().unwrap();
        clear();
        note(0, "C:/tdeeeg/0.mp4");
        note(-3, "C:/tdeeeg/-3.mp4");
        assert_eq!(get(0), None);
        assert_eq!(get(-3), None);
        assert_eq!(len(), 0);
    }

    #[test]
    fn clear_drops_everything() {
        let _guard = TEST_LOCK.lock().unwrap();
        clear();
        note(11, "C:/tdeeeg/11.mp4");
        assert!(get(11).is_some());
        clear();
        assert!(get(11).is_none());
        assert_eq!(len(), 0);
    }

    #[test]
    fn notes_typed_file_through_declaration_layer() {
        let _guard = TEST_LOCK.lock().unwrap();
        clear();
        // 完整声明层形状：file.local 是 localFile，必填字段齐全 → 走 typed 内核。
        assert!(note_file(&json!({
            "@type": "file",
            "id": 21,
            "size": 1024,
            "expected_size": 1024,
            "local": {
                "@type": "localFile",
                "path": "C:/tdeeeg/21.mp4",
                "can_be_downloaded": false,
                "can_be_deleted": true,
                "is_downloading_active": false,
                "is_downloading_completed": true,
                "download_offset": 0,
                "downloaded_prefix_size": 0,
                "downloaded_size": 1024
            }
        })));
        assert_eq!(get(21).as_deref(), Some(Path::new("C:/tdeeeg/21.mp4")));
    }

    #[test]
    fn note_file_tolerates_string_ids() {
        let _guard = TEST_LOCK.lock().unwrap();
        clear();
        // TDLib 对某些 int64 用字符串下发，file_id 也可能这样来。
        assert!(note_file(&json!({
            "@type": "file",
            "id": "12",
            "size": 10,
            "local": { "path": "C:/tdeeeg/12.mp4", "is_downloading_completed": true }
        })));
        assert_eq!(get(12).as_deref(), Some(Path::new("C:/tdeeeg/12.mp4")));
    }
}
