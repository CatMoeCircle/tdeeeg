//! Small framework-independent application helpers.

use super::*;

/// TDLib `file` 对象 → 头像贴图管线（updateFile / file 回复共用）。
///
/// 只接受**下载完成**的文件：下载中的 `local.path` 也可能非空，交给解码器会把
/// 半张 JPEG 解成灰边图，而且 RGBA 缓存后不会再刷新（就是「图片加载一半」）。
pub(crate) fn note_avatar_file(file: &Value) {
    if let Some((file_id, path)) = avatar_file_path(file) {
        if std::env::var_os("TD_TRACE").is_some() {
            eprintln!("[avatar] file ready {file_id}");
        }
        crate::ui::components::avatars::note_file(file_id, path);
        return;
    }
    let file_id = file.get("id").and_then(Value::as_i64).unwrap_or(0) as i32;
    if file_id != 0 && avatar_file_removed_legacy(file) {
        // 存储优化删了本地缓存：让头像缓存作废旧落盘路径，重新排队下载。
        forget_avatar_file(file_id);
    }
}

/// 有效头像文件：file_id 非 0、整份文件下载完成、local.path 非空。
fn avatar_file_path(file: &Value) -> Option<(i32, &std::path::Path)> {
    let file_id = file.get("id").and_then(Value::as_i64).unwrap_or(0) as i32;
    if file_id == 0 || !crate::store::models::file_downloaded(file) {
        return None;
    }
    let path = file
        .pointer("/local/path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())?;
    Some((file_id, std::path::Path::new(path)))
}

/// 本地完整文件已被 TDLib 清掉（存储优化删缓存 / 文件被清理）。
fn avatar_file_removed_legacy(file: &Value) -> bool {
    let Some(local) = file.get("local") else {
        return false;
    };
    let path = local
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let completed = local
        .get("is_downloading_completed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let active = local
        .get("is_downloading_active")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    path.is_empty() && !completed && !active
}

/// 通知头像管线：某个 file_id 的本地完整文件已不存在。
fn forget_avatar_file(file_id: i32) {
    if std::env::var_os("TD_TRACE").is_some() {
        eprintln!("[avatar] file removed locally {file_id}");
    }
    crate::ui::components::avatars::forget_file(file_id);
}

pub(crate) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema_file(completed: bool, path: &str) -> Value {
        json!({
            "@type": "file",
            "id": 5,
            "size": 100,
            "expected_size": 100,
            "local": {
                "@type": "localFile",
                "path": path,
                "can_be_downloaded": true,
                "can_be_deleted": false,
                "is_downloading_active": !completed,
                "is_downloading_completed": completed,
                "download_offset": 0,
                "downloaded_prefix_size": 0,
                "downloaded_size": if completed { 100 } else { 10 },
            },
            "remote": {
                "@type": "remoteFile",
                "id": "r5",
                "unique_id": "u5",
                "is_uploading_active": false,
                "is_uploading_completed": true,
                "uploaded_size": 100,
            },
        })
    }

    /// JSON 夹具：只有下载完成且路径非空才算头像可用。
    #[test]
    fn avatar_file_requires_completed_file() {
        for (completed, path, want) in [
            (true, "C:/a.jpg", true),
            (false, "C:/a.jpg", false),
            (true, "", false),
        ] {
            let value = schema_file(completed, path);
            assert_eq!(
                avatar_file_path(&value).is_some(),
                want,
                "completed={completed} path={path:?}"
            );
        }
        // 字段不全的测试夹具照常处理：file_id 0 直接忽略。
        note_avatar_file(&json!({ "id": 0 }));
    }

    /// TDLib 存储优化清掉本地缓存（path 空 + 未下载 + 非下载中）→ 头像管线作废旧路径。
    #[test]
    fn avatar_file_detects_locally_removed_file() {
        let mut removed = schema_file(false, "");
        removed["local"]["is_downloading_active"] = json!(false);
        assert!(avatar_file_path(&removed).is_none());
        assert!(avatar_file_removed_legacy(&removed));

        crate::ui::components::avatars::reset();
        note_avatar_file(&removed);
        assert!(
            crate::ui::components::avatars::is_forgotten_for_test(5),
            "本地文件被清理后必须作废头像快照路径"
        );
        crate::ui::components::avatars::reset();

        // 下载中的前缀文件不能判定为删除。
        let mut downloading = schema_file(false, "");
        downloading["local"]["is_downloading_active"] = json!(true);
        downloading["local"]["path"] = json!("C:/a.jpg.part");
        assert!(!avatar_file_removed_legacy(&downloading));

        // 下载完成后恢复正常路径。
        let ready = schema_file(true, "C:/a.jpg");
        assert!(!avatar_file_removed_legacy(&ready));
        assert!(avatar_file_path(&ready).is_some());
    }
}
