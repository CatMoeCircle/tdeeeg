//! 上传任务跟踪。
//!
//! TDLib 只在 `file.remote` 上暴露上传状态（`is_uploading_active` /
//! `is_uploading_completed` / `uploaded_size`），**没有**「列出全部上传」的请求，
//! 也没有取消上传的接口。因此这里的取舍是：
//!
//! - 只跟踪**本进程刚发出的附件**：发送时按本地路径登记一条种子，`updateFile`
//!   到达后按 `file.local.path` 认领。这样不会把历史文件、别处产生的上传误报成
//! 「正在上传」（Rust 端做全局扫描，代价是把陈旧条目录进面板）。
//! - 认领后由 `remote` 驱动进度：`uploaded_size` 是服务端真正收到的字节数。
//! - 面板只给「移出列表」：TDLib 没有取消上传的 API，画暂停 / 取消就是假按钮。

use serde_json::Value;

/// 发送时登记的种子：等 `updateFile` 按本地路径认领。
#[derive(Debug, Clone)]
struct UploadSeed {
    /// 规范化后的本地路径（小写 + 统一分隔符），用于跨平台匹配。
    key: String,
    file_name: String,
    chat_title: String,
}

#[derive(Debug, Clone)]
struct UploadItem {
    file_id: i32,
    file_name: String,
    chat_title: String,
    size: i64,
    uploaded: i64,
    completed: bool,
    path: String,
    /// 上一次采样时刻与字节数：TDLib 不给上传速度，按差值算。
    last_sample_at: f64,
    last_sample_uploaded: i64,
    speed: f64,
}

/// 面板用的上传条目（字段名与下载快照保持一致，UI 直接复用同一个解析函数）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct UploadItemSnapshot {
    pub file_id: i32,
    pub status: String,
    pub file_name: String,
    pub chat_title: String,
    pub size: i64,
    /// UI 的 DownloadItem 按 `downloaded` 读进度字节，这里填入已上传字节。
    pub downloaded: i64,
    pub speed: f64,
    pub path: String,
    pub attempts: u32,
    pub ready_at: f64,
    pub is_upload: bool,
}

#[derive(Debug, Default)]
pub struct UploadTracker {
    seeds: Vec<UploadSeed>,
    items: Vec<UploadItem>,
    now: f64,
}

/// 本地路径规范化：大小写与分隔符差异不该导致认领失败。
fn normalize(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

impl UploadTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// 发送附件时登记：等对应的 `updateFile` 到达。
    ///
    /// `path` 为空或文件不存在的调用直接忽略（调用方不必先判断）。
    pub fn register(&mut self, path: &str, file_name: &str, chat_title: &str) {
        if path.trim().is_empty() {
            return;
        }
        let key = normalize(path);
        // 同一路径可能连续发送多次：保留多条种子，`observe` 按先后各认领一条。
        self.seeds.push(UploadSeed {
            key,
            file_name: file_name.to_string(),
            chat_title: chat_title.to_string(),
        });
        // 种子只是「等待认领」的短期状态，长期不认领会一直挂着：
        // 发出去却完全没有 updateFile（例如消息发送失败）时按 64 条封顶。
        if self.seeds.len() > 64 {
            self.seeds.remove(0);
        }
    }

    /// 消费一条 TDLib `file` 对象（`updateFile.file` 或 `file` 回复本身）。
    pub fn observe(&mut self, file: &Value, now: f64) {
        self.now = now;
        let Some(file_id) = file.get("id").and_then(Value::as_i64) else {
            return;
        };
        let file_id = file_id as i32;
        if file_id <= 0 {
            return;
        }
        let uploading = file
            .pointer("/remote/is_uploading_active")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let completed = file
            .pointer("/remote/is_uploading_completed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let uploaded = file
            .pointer("/remote/uploaded_size")
            .and_then(Value::as_i64)
            .unwrap_or_default()
            .max(0);
        let size = file
            .get("size")
            .and_then(Value::as_i64)
            .or_else(|| file.get("expected_size").and_then(Value::as_i64))
            .unwrap_or_default()
            .max(0);
        let path = file
            .pointer("/local/path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        // 已在跟踪：只更新进度（不再要求 uploading 为真，完成那一帧它已经是 false）。
        if let Some(item) = self.items.iter_mut().find(|item| item.file_id == file_id) {
            apply(item, uploaded, size, completed, now);
            return;
        }

        // 新条目：必须是「正在上传」或「刚上传完」，且能对上本进程登记的种子。
        if !uploading && !completed {
            return;
        }
        if path.is_empty() {
            return;
        }
        let key = normalize(&path);
        let Some(index) = self.seeds.iter().position(|seed| seed.key == key) else {
            // 没有种子 = 不是本进程刚发的（历史文件 / 其它来源）：不跟踪。
            return;
        };
        let seed = self.seeds.remove(index);
        let file_name = file
            .pointer("/local/path")
            .and_then(Value::as_str)
            .and_then(|path| std::path::Path::new(path).file_name())
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .filter(|name| !name.is_empty())
            .unwrap_or(seed.file_name);
        let mut item = UploadItem {
            file_id,
            file_name,
            chat_title: seed.chat_title,
            size,
            uploaded,
            completed,
            path,
            last_sample_at: now,
            last_sample_uploaded: uploaded,
            speed: 0.0,
        };
        apply(&mut item, uploaded, size, completed, now);
        self.items.push(item);
    }

    /// 从列表移出一条（不取消上传：TDLib 没有这个能力）。
    pub fn dismiss(&mut self, file_id: i32) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.file_id != file_id);
        self.items.len() != before
    }

    /// 上传任务快照：进行中在前，已完成的按认领顺序在后。
    pub fn snapshot(&self) -> Vec<UploadItemSnapshot> {
        let mut out: Vec<UploadItemSnapshot> = self
            .items
            .iter()
            .map(|item| UploadItemSnapshot {
                file_id: item.file_id,
                status: if item.completed {
                    "uploaded".to_owned()
                } else {
                    "uploading".to_owned()
                },
                file_name: item.file_name.clone(),
                chat_title: item.chat_title.clone(),
                size: item.size,
                downloaded: item.uploaded,
                speed: item.speed,
                path: item.path.clone(),
                attempts: 0,
                ready_at: 0.0,
                is_upload: true,
            })
            .collect();
        out.sort_by_key(|item| item.status != "uploading");
        out
    }

    pub fn active_len(&self) -> usize {
        self.items.iter().filter(|item| !item.completed).count()
    }

    pub fn reset(&mut self) {
        self.seeds.clear();
        self.items.clear();
        self.now = 0.0;
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.items.len()
    }
}

/// 更新一条上传的进度与速度（只认前进的字节数，避免重试回退把速度算成负数）。
fn apply(item: &mut UploadItem, uploaded: i64, size: i64, completed: bool, now: f64) {
    if size > 0 {
        item.size = size;
    }
    if uploaded >= item.uploaded {
        let elapsed = now - item.last_sample_at;
        if elapsed > 0.0 {
            item.speed = ((uploaded - item.last_sample_uploaded).max(0) as f64 / elapsed).max(0.0);
        }
        item.last_sample_at = now;
        item.last_sample_uploaded = uploaded;
        item.uploaded = uploaded;
    }
    if completed {
        item.completed = true;
        item.speed = 0.0;
        if item.size > 0 {
            item.uploaded = item.size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(id: i32, path: &str, size: i64, uploaded: i64, active: bool, done: bool) -> Value {
        json!({
            "@type": "file",
            "id": id,
            "size": size,
            "local": { "path": path },
            "remote": {
                "is_uploading_active": active,
                "is_uploading_completed": done,
                "uploaded_size": uploaded
            }
        })
    }

    #[test]
    fn tracks_only_registered_seeds() {
        let mut tracker = UploadTracker::new();
        // 没有种子：历史文件 / 别处产生的上传都不进列表。
        tracker.observe(&file(1, "C:/a.jpg", 100, 40, true, false), 1.0);
        assert_eq!(tracker.len(), 0);

        tracker.register("C:/a.jpg", "a.jpg", "设计群");
        tracker.observe(&file(1, "C:/a.jpg", 100, 40, true, false), 1.0);
        assert_eq!(tracker.len(), 1);
        let snapshot = tracker.snapshot();
        assert_eq!(snapshot[0].status, "uploading");
        assert_eq!(snapshot[0].downloaded, 40);
        assert_eq!(snapshot[0].chat_title, "设计群");
        assert!(snapshot[0].is_upload);
    }

    #[test]
    fn path_match_is_case_and_separator_insensitive() {
        let mut tracker = UploadTracker::new();
        tracker.register("C:\\Users\\me\\PIC.JPG", "PIC.JPG", "私聊");
        tracker.observe(&file(2, "c:/users/me/pic.jpg", 10, 5, true, false), 1.0);
        assert_eq!(tracker.len(), 1);
    }

    #[test]
    fn completion_snaps_progress_to_size() {
        let mut tracker = UploadTracker::new();
        tracker.register("/tmp/v.mp4", "v.mp4", "群组");
        tracker.observe(&file(3, "/tmp/v.mp4", 1000, 400, true, false), 1.0);
        // 完成帧 is_uploading_active 已经是 false，仍要认领并置完成。
        tracker.observe(&file(3, "/tmp/v.mp4", 1000, 1000, false, true), 2.0);
        let snapshot = tracker.snapshot();
        assert_eq!(snapshot[0].status, "uploaded");
        assert_eq!(snapshot[0].downloaded, 1000);
        assert_eq!(snapshot[0].speed, 0.0);
        assert_eq!(tracker.active_len(), 0);
    }

    #[test]
    fn speed_never_goes_negative_on_retry() {
        let mut tracker = UploadTracker::new();
        tracker.register("/tmp/b.zip", "b.zip", "频道");
        tracker.observe(&file(4, "/tmp/b.zip", 100, 80, true, false), 1.0);
        // 字节数回退（重传）：不改已上传值，速度不能是负的。
        tracker.observe(&file(4, "/tmp/b.zip", 100, 20, true, false), 2.0);
        let snapshot = tracker.snapshot();
        assert_eq!(snapshot[0].downloaded, 80);
        assert!(snapshot[0].speed >= 0.0);
    }

    #[test]
    fn dismiss_removes_entry_without_touching_others() {
        let mut tracker = UploadTracker::new();
        tracker.register("/tmp/a.bin", "a.bin", "A");
        tracker.register("/tmp/b.bin", "b.bin", "B");
        tracker.observe(&file(5, "/tmp/a.bin", 10, 10, false, true), 1.0);
        tracker.observe(&file(6, "/tmp/b.bin", 10, 4, true, false), 1.0);
        assert_eq!(tracker.len(), 2);
        assert!(tracker.dismiss(5));
        assert_eq!(tracker.len(), 1);
        assert!(!tracker.dismiss(5));
    }

    #[test]
    fn second_send_of_same_path_gets_its_own_entry() {
        let mut tracker = UploadTracker::new();
        tracker.register("/tmp/x.jpg", "x.jpg", "A");
        tracker.observe(&file(7, "/tmp/x.jpg", 10, 10, false, true), 1.0);
        tracker.register("/tmp/x.jpg", "x.jpg", "B");
        tracker.observe(&file(8, "/tmp/x.jpg", 10, 3, true, false), 2.0);
        assert_eq!(tracker.len(), 2);
        let snapshot = tracker.snapshot();
        // 进行中的排前面。
        assert_eq!(snapshot[0].status, "uploading");
        assert_eq!(snapshot[1].chat_title, "A");
    }
}
