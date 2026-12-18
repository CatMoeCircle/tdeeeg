//! Per-account, per-chat reading anchors. Invalid or unreadable state is ignored.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct SavedReadingPosition {
    pub(super) message_id: i64,
    pub(super) offset: f32,
    pub(super) bottom: bool,
    #[serde(default)]
    pub(super) read_inbox_max_id: i64,
}

impl SavedReadingPosition {
    fn is_valid(self) -> bool {
        self.message_id > 0 && self.offset.is_finite()
    }

    /// 用会话当前的已读标记刷新锚点里记录的 `read_inbox_max_id`。
    ///
    /// 每帧快照里的标记来自那一帧的会话状态；退出时 TDLib 的 `updateChatReadInbox`
    /// 可能还没到，旧值会让下次 `open_chat` 的 `read_inbox_max_id == last_read`
    /// 判定把锚点当成过期位置丢掉。`None` 表示当前还不掌握标记（会话快照未到），
    /// 保留锚点里原来的值，不能凭空清零。
    pub(super) fn with_read_marker(mut self, marker: Option<i64>) -> Self {
        if let Some(marker) = marker {
            self.read_inbox_max_id = marker;
        }
        self
    }
}

pub(super) fn path(account_dir: &Path, chat_id: i64) -> PathBuf {
    account_dir
        .join("reading-positions")
        .join(format!("{chat_id}.json"))
}

pub(super) fn load(path: &Path) -> Option<SavedReadingPosition> {
    let contents = match std::fs::read(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            eprintln!("[reading-position] 读取 {} 失败: {error}", path.display());
            return None;
        }
    };
    match serde_json::from_slice::<SavedReadingPosition>(&contents) {
        Ok(position) if position.is_valid() => Some(position),
        Ok(_) => {
            eprintln!("[reading-position] 忽略无效位置 {}", path.display());
            None
        }
        Err(error) => {
            eprintln!("[reading-position] 解析 {} 失败: {error}", path.display());
            None
        }
    }
}

pub(super) fn save(path: &Path, position: SavedReadingPosition) {
    // serde_json encodes non-finite floats as null; reject them before writing.
    if !position.is_valid() {
        eprintln!("[reading-position] 拒绝保存无效位置 {}", path.display());
        return;
    }
    let contents = match serde_json::to_vec(&position) {
        Ok(contents) => contents,
        Err(error) => {
            eprintln!("[reading-position] 序列化 {} 失败: {error}", path.display());
            return;
        }
    };
    let tmp = path.with_extension("json.tmp");
    let result = (|| -> std::io::Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        {
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(&contents)?;
            file.sync_all()?;
        }
        // std::fs::rename replaces an existing file on Windows as well
        // (MoveFileExW + REPLACE_EXISTING). Never delete the old anchor first.
        std::fs::rename(&tmp, path)
    })();
    if let Err(error) = result {
        eprintln!("[reading-position] 保存 {} 失败: {error}", path.display());
        if let Err(cleanup) = std::fs::remove_file(&tmp) {
            if cleanup.kind() != std::io::ErrorKind::NotFound {
                eprintln!("[reading-position] 清理 {} 失败: {cleanup}", tmp.display());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个测试用独立临时目录（并行测试互不干扰，也不碰真实账户目录）。
    fn unique_temp_dir() -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        loop {
            let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let candidate = std::env::temp_dir().join(format!(
                "tdeeeg-reading-position-{}-{sequence}",
                std::process::id()
            ));
            match std::fs::create_dir(&candidate) {
                Ok(()) => return candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test directory: {error}"),
            }
        }
    }

    /// 临时账户目录 + 一个会话的锚点文件；Drop 只删除本次测试自己建的路径。
    struct TempAnchor {
        dir: PathBuf,
        chat_id: i64,
    }

    impl TempAnchor {
        fn new(chat_id: i64) -> Self {
            Self {
                dir: unique_temp_dir(),
                chat_id,
            }
        }

        fn path(&self) -> PathBuf {
            path(&self.dir, self.chat_id)
        }
    }

    impl Drop for TempAnchor {
        fn drop(&mut self) {
            let file = self.path();
            let _ = std::fs::remove_file(file.with_extension("json.tmp"));
            let _ = std::fs::remove_file(file);
            let _ = std::fs::remove_dir(self.dir.join("reading-positions"));
            let _ = std::fs::remove_dir(&self.dir);
        }
    }

    #[test]
    fn serialization_round_trip() {
        for bottom in [false, true] {
            let position = SavedReadingPosition {
                message_id: i64::MAX,
                offset: -42.25,
                bottom,
                read_inbox_max_id: 123,
            };
            let value = serde_json::to_value(position).unwrap();
            assert_eq!(value["message_id"], i64::MAX);
            assert_eq!(value["offset"], -42.25);
            assert_eq!(value["bottom"], bottom);
            assert_eq!(value["read_inbox_max_id"], 123);
            let decoded: SavedReadingPosition = serde_json::from_value(value).unwrap();
            assert_eq!(decoded, position);
            assert!(decoded.is_valid());
        }
    }

    #[test]
    fn older_positions_default_the_read_marker() {
        let position: SavedReadingPosition =
            serde_json::from_str(r#"{"message_id":1,"offset":0,"bottom":false}"#).unwrap();
        assert_eq!(position.read_inbox_max_id, 0);
        assert!(position.is_valid());
    }

    #[test]
    fn saving_twice_replaces_the_existing_file() {
        let temp = TempAnchor::new(-100123);
        let file = temp.path();
        let first = SavedReadingPosition {
            message_id: 1,
            offset: 12.5,
            bottom: false,
            read_inbox_max_id: 10,
        };
        let second = SavedReadingPosition {
            message_id: 2,
            offset: -4.25,
            bottom: true,
            read_inbox_max_id: 20,
        };
        save(&file, first);
        assert_eq!(load(&file), Some(first));
        save(&file, second);
        assert_eq!(load(&file), Some(second));
        assert!(!file.with_extension("json.tmp").exists());
    }

    #[test]
    fn read_marker_refresh_overrides_only_known_markers() {
        let position = SavedReadingPosition {
            message_id: 7,
            offset: 1.0,
            bottom: false,
            read_inbox_max_id: 30,
        };
        assert_eq!(position.with_read_marker(Some(42)).read_inbox_max_id, 42);
        // 会话快照还没到（None）：保留锚点原来的值，不能凭空清零 / 误判过期。
        assert_eq!(position.with_read_marker(None).read_inbox_max_id, 30);
        // TDLib 的标记可以是 0（全部未读）：同样以会话当前值为准。
        assert_eq!(position.with_read_marker(Some(0)).read_inbox_max_id, 0);
        // 刷新只动标记，锚点消息与像素原样保留。
        let refreshed = position.with_read_marker(Some(42));
        assert_eq!(refreshed.message_id, 7);
        assert_eq!(refreshed.offset, 1.0);
        assert_eq!(refreshed.bottom, position.bottom);
    }

    #[test]
    fn refreshed_marker_is_persisted_so_restore_accepts_the_anchor() {
        let temp = TempAnchor::new(-100124);
        let file = temp.path();
        // 每帧写下的旧标记是 30；退出时 TDLib 已推进到 42。
        let recorded = SavedReadingPosition {
            message_id: 40,
            offset: -8.0,
            bottom: false,
            read_inbox_max_id: 30,
        };
        let current_marker = 42;
        save(&file, recorded.with_read_marker(Some(current_marker)));
        let loaded = load(&file).expect("saved anchor");
        assert_eq!(loaded.read_inbox_max_id, current_marker);
        assert_eq!(loaded.message_id, 40, "刷新标记不能改锚点消息 / 像素");
        assert_eq!(loaded.offset, -8.0);
        // 下次 open_chat 的过期判定是 `read_inbox_max_id == last_read`：刷新后必须通过。
        assert!(
            Some(loaded)
                .filter(|position| position.read_inbox_max_id == current_marker)
                .is_some(),
            "落盘标记必须等于当前标记，否则恢复时会被误判过期"
        );
        // 不刷新只会落盘旧标记，下一次就被当成过期位置丢掉（本 bug 的回归点）。
        assert!(Some(recorded)
            .filter(|position| position.read_inbox_max_id == current_marker)
            .is_none());
    }

    #[test]
    fn rejects_invalid_positions() {
        let position = SavedReadingPosition {
            message_id: 1,
            offset: 0.0,
            bottom: false,
            read_inbox_max_id: 0,
        };
        for message_id in [i64::MIN, -1, 0] {
            assert!(!SavedReadingPosition {
                message_id,
                ..position
            }
            .is_valid());
        }
        for offset in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(!SavedReadingPosition { offset, ..position }.is_valid());
        }
        for offset in [f32::MIN, -1.0, 0.0, f32::MAX] {
            assert!(SavedReadingPosition { offset, ..position }.is_valid());
        }
        for json in [
            r#"{"message_id":1,"offset":null,"bottom":false}"#,
            r#"{"message_id":1,"offset":1e1000,"bottom":false}"#,
            r#"{"message_id":1,"offset":0}"#,
        ] {
            assert!(serde_json::from_str::<SavedReadingPosition>(json).is_err());
        }
    }

    #[test]
    fn paths_stay_inside_the_account() {
        let account = Path::new("data").join("accounts").join("123");
        for chat_id in [1, -1001234567890, i64::MIN, i64::MAX] {
            assert_eq!(
                path(&account, chat_id),
                account
                    .join("reading-positions")
                    .join(format!("{chat_id}.json"))
            );
        }
        assert_ne!(
            path(&account, 123),
            path(&Path::new("data").join("accounts").join("456"), 123)
        );
    }
}
