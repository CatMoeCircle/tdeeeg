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
