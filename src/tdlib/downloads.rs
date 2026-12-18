//! 文件下载调度：按 `file_id` 单飞去重、优先级、并发/排队硬上限与重试退避。
//!
//! 与 `queue::RequestQueue` 的分工：
//! - 通用请求用调用方给的字符串 key 去重，`@extra` 就是 key —— App 的大量逻辑
//!   （语言包、设置、资料页……）按它路由，所以这部分保持原样；
//! - 下载调度自己生成单调递增的 seq token（`dl:<n>`）写进 `@extra`。token 每次
//!   尝试都会重新生成，因此超时重试/取消之后迟到的旧回复不会污染当前状态。
//!
//! 调度器不直接发请求：`drain_downloads` 返回本帧要发出的 `downloadFile`，
//! 由调用方交给 TDLib；`observe_download` 消费回来的 `file` / `updateFile` /
//! `error`。这样单元测试不需要真实的 TDLib。

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::tdlib::api::td_api as td;

use super::queue::Priority;

/// 同时进行的下载上限。TDLib 侧还有连接数限制，这里再压一层，保证
/// 头像/预览之类的小请求不会被几十个大文件挤死。
pub const DOWNLOAD_ACTIVE_MAX: usize = 8;
/// 排队上限；满了以后新的下载请求直接拒绝（硬上限，不无限囤积）。
pub const DOWNLOAD_PENDING_MAX: usize = 512;
/// 单次 drain 最多发几条：下载是重活，宁可每帧少量推进。
pub const DOWNLOAD_BATCH_MAX: usize = 4;
/// 多久没有进度就判定这次尝试卡死（秒）。
pub const DOWNLOAD_TIMEOUT_SECS: f64 = 15.0;
/// 重试退避基数（秒），按 2 的幂增长。
pub const DOWNLOAD_RETRY_BASE_SECS: f64 = 1.0;
/// 退避上限（秒）：文件可能暂时不可用，但没必要无限拉长。
pub const DOWNLOAD_RETRY_MAX_SECS: f64 = 60.0;

/// 下载请求的所属作用域。
///
/// 表情 / 贴纸 / GIF 面板的预览图随视口变化：用户滚动后旧位置的排队必须能整批撤掉，
/// 否则几百张小图会把 `DOWNLOAD_PENDING_MAX` 占满、把新视口的图排在最后。按作用域
/// 收敛只影响自己的条目，头像 / 媒体等其它下载不受牵连。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadScope {
    /// 其它所有下载（头像、媒体、礼物…）。
    General,
    /// 表情 / 贴纸 / GIF 面板的预览图。
    EmojiMedia,
}

/// 下载管理面板使用的单文件真实状态。
#[derive(Debug, Clone, serde::Serialize)]
pub struct DownloadItemSnapshot {
    pub file_id: i32,
    pub status: String,
    pub file_name: String,
    pub size: i64,
    pub downloaded: i64,
    pub speed: f64,
    pub path: String,
    pub attempts: u32,
    pub ready_at: f64,
}

#[derive(Debug, Clone, Default)]
struct DownloadMetadata {
    file_name: String,
    size: i64,
    path: String,
}

#[derive(Debug)]
struct PendingDownload {
    file_id: i32,
    priority: Priority,
    scope: DownloadScope,
    /// 入队序号：同优先级按它先来后到。
    seq: u64,
    /// 已经尝试过几次（0 = 还没发出去过）。
    attempts: u32,
    /// 退避到期时间；到了才允许再次发出。
    ready_at: f64,
}

#[derive(Debug)]
struct ActiveDownload {
    file_id: i32,
    priority: Priority,
    scope: DownloadScope,
    attempts: u32,
    last_progress: f64,
    progressed: bool,
    downloaded: i64,
    unique_id: String,
    last_sample_at: f64,
    last_sample_downloaded: i64,
    speed: f64,
}

#[derive(Debug, Default)]
pub struct DownloadScheduler {
    pending: Vec<PendingDownload>,
    active: HashMap<String, ActiveDownload>,
    metadata: HashMap<i32, DownloadMetadata>,
    completed: std::collections::VecDeque<DownloadItemSnapshot>,
    seq: u64,
    now: f64,
    sent_total: u64,
    completed_total: u64,
    paused: std::collections::HashSet<i32>,
}

impl DownloadScheduler {
    pub fn new() -> Self {
        Self::default()
    }

    /// 请求下载 `file_id`。已在排队/下载中时返回 `false` 并只升级优先级。
    ///
    /// 排队已满（`DOWNLOAD_PENDING_MAX`）时也返回 `false`，由调用方下帧再试；
    /// 正在下载的条目不受排队上限影响。
    pub fn request_download(&mut self, file_id: i32, priority: Priority, now: f64) -> bool {
        self.request_download_scoped(file_id, priority, now, DownloadScope::General)
    }

    /// 同 [`Self::request_download`]，但给下载打上作用域标签。
    ///
    /// 同一个 `file_id` 已经在排队 / 下载中时只升级优先级，**不改变**原作用域
    /// （先入为主的调用方负责回收，避免两个模块互相撤对方的排队）。
    pub fn request_download_scoped(
        &mut self,
        file_id: i32,
        priority: Priority,
        now: f64,
        scope: DownloadScope,
    ) -> bool {
        self.now = now;

        if let Some(active) = self.active.values_mut().find(|a| a.file_id == file_id) {
            // 单飞：已经在下载就不重复发；但把更高优先级记下来，重试时生效。
            if priority < active.priority {
                active.priority = priority;
            }
            return false;
        }
        if let Some(pending) = self.pending.iter_mut().find(|p| p.file_id == file_id) {
            if priority < pending.priority {
                pending.priority = priority;
            }
            return false;
        }
        if self.pending.len() >= DOWNLOAD_PENDING_MAX {
            return false;
        }

        self.seq = self.seq.saturating_add(1);
        self.pending.push(PendingDownload {
            file_id,
            priority,
            scope,
            seq: self.seq,
            attempts: 0,
            ready_at: now,
        });
        true
    }

    /// 取出本帧最多 `budget` 条可发的 `downloadFile`（还会受小批量与并发上限限制）。
    ///
    /// 顺序：先回收超时/无进度的下载（重新排队并进入退避），再按
    /// 优先级 + 入队顺序发到空余的 active 槽位。
    pub fn drain_downloads(&mut self, now: f64, budget: usize) -> Vec<Value> {
        self.now = now;
        self.reap(now);

        let slots = DOWNLOAD_ACTIVE_MAX.saturating_sub(self.active.len());
        let limit = budget.min(DOWNLOAD_BATCH_MAX).min(slots);
        if limit == 0 {
            return Vec::new();
        }

        self.pending.sort_by_key(|p| (p.priority, p.seq));
        let mut picks = Vec::with_capacity(limit);
        for (index, pending) in self.pending.iter().enumerate() {
            if picks.len() >= limit {
                break;
            }
            if pending.ready_at <= now {
                picks.push(index);
            }
        }
        let mut taken = Vec::with_capacity(picks.len());
        for index in picks.into_iter().rev() {
            taken.push(self.pending.remove(index));
        }
        taken.reverse();

        let mut out = Vec::with_capacity(taken.len());
        for pending in taken {
            self.seq = self.seq.saturating_add(1);
            let token = format!("dl:{}", self.seq);
            let request = typed_request(
                td::download_file(
                    pending.file_id,
                    td_priority(pending.priority) as i32,
                    0,
                    0,
                    false,
                )
                .with_extra(&token),
            );
            self.active.insert(
                token.clone(),
                ActiveDownload {
                    file_id: pending.file_id,
                    priority: pending.priority,
                    scope: pending.scope,
                    attempts: pending.attempts,
                    last_progress: now,
                    progressed: false,
                    downloaded: 0,
                    unique_id: String::new(),
                    last_sample_at: now,
                    last_sample_downloaded: 0,
                    speed: 0.0,
                },
            );
            self.sent_total = self.sent_total.saturating_add(1);
            out.push(request);
        }
        out
    }

    /// 观察一条 TDLib 回复/更新（`file` / `updateFile` / `error`）。
    ///
    /// - 带 `@extra` 的回复只接受当前 active 的 token；旧尝试的迟到回复直接忽略；
    /// - `updateFile` 没有 token，按 `file_id` 找到 active；
    /// - `remote.unique_id` 变化：丢掉该 file_id 的排队/下载状态，让调用方重新请求；
    /// - `local.is_downloading_completed`：完成并清理；
    /// - `error`：当前 token 失败，进入指数退避重试。
    pub fn observe_download(&mut self, update: &Value) {
        self.observe_download_legacy(update);
    }

    fn observe_download_legacy(&mut self, update: &Value) {
        let kind = update
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let token = update
            .get("@extra")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if kind == "error" {
            if self.active.contains_key(token) {
                self.retry_active(token, self.now);
            }
            return;
        }
        let file = match kind {
            "file" => update,
            "updateFile" => match update.get("file") {
                Some(file) => file,
                None => return,
            },
            _ => return,
        };
        let Some(file_id) = file.get("id").and_then(Value::as_i64) else {
            return;
        };
        let file_id = file_id as i32;
        let path = file
            .pointer("/local/path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let file_name = std::path::Path::new(&path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_owned();
        let size = file
            .get("size")
            .and_then(Value::as_i64)
            .filter(|value| *value > 0)
            .or_else(|| file.get("expected_size").and_then(Value::as_i64))
            .unwrap_or_default();
        self.metadata.insert(
            file_id,
            DownloadMetadata {
                file_name: if file_name.is_empty() {
                    format!("file-{file_id}")
                } else {
                    file_name
                },
                size,
                path,
            },
        );
        let active_token = if token.is_empty() {
            self.active
                .iter()
                .find(|(_, active)| active.file_id == file_id)
                .map(|(token, _)| token.clone())
        } else {
            match self.active.get(token) {
                Some(active) if active.file_id == file_id => Some(token.to_owned()),
                _ => None,
            }
        };
        let Some(active_token) = active_token else {
            return;
        };
        let unique_id = file
            .pointer("/remote/unique_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !unique_id.is_empty() {
            if let Some(active) = self.active.get(&active_token) {
                if !active.unique_id.is_empty() && active.unique_id != unique_id {
                    self.reset_file(file_id);
                    return;
                }
            }
        }
        let completed = file
            .pointer("/local/is_downloading_completed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let downloaded = file
            .pointer("/local/downloaded_size")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        if completed {
            if let Some(active) = self.active.remove(&active_token) {
                self.push_completed(file_id, active.downloaded.max(downloaded), active.attempts);
            }
            self.pending.retain(|pending| pending.file_id != file_id);
            self.completed_total = self.completed_total.saturating_add(1);
            return;
        }
        if let Some(active) = self.active.get_mut(&active_token) {
            if active.unique_id.is_empty() && !unique_id.is_empty() {
                active.unique_id = unique_id.to_owned();
            }
            if downloaded > active.downloaded {
                let elapsed = self.now - active.last_sample_at;
                if elapsed > 0.0 {
                    active.speed = ((downloaded - active.last_sample_downloaded).max(0) as f64
                        / elapsed)
                        .max(0.0);
                }
                active.last_sample_at = self.now;
                active.last_sample_downloaded = downloaded;
                active.downloaded = downloaded;
                active.progressed = true;
            }
        }
    }

    /// 当前 token 的请求失败（`error` 回复等）：进入退避重试。
    ///
    /// token 不是当前 active（已经重试/完成/取消）时无事发生。
    pub fn fail_download(&mut self, token: &str, now: f64) {
        self.now = now;
        self.retry_active(token, now);
    }

    /// 取消某个文件的下载（排队或进行中都算）。返回要发给 TDLib 的
    /// 暂停 / 继续一个正在下载的文件，返回要发给 TDLib 的 `toggleDownloadIsPaused`。
    ///
    /// 只对 `active` 里的条目有效：还在排队（没发出去）的文件不需要暂停。
    /// 返回 `None` 表示这条不在下载中。
    pub fn set_paused(&mut self, file_id: i32, paused: bool) -> Option<Value> {
        if !self.active.values().any(|active| active.file_id == file_id) {
            return None;
        }
        if paused {
            self.paused.insert(file_id);
        } else {
            self.paused.remove(&file_id);
        }
        Some(typed_request(td::toggle_download_is_paused(
            file_id, paused,
        )))
    }

    /// 该文件当前是否处于暂停态。
    pub fn is_paused(&self, file_id: i32) -> bool {
        self.paused.contains(&file_id)
    }

    /// `cancelDownloadFile`；没有跟踪该文件时返回 `None`。
    pub fn cancel_download(&mut self, file_id: i32) -> Option<Value> {
        let had_active = self.active.values().any(|active| active.file_id == file_id);
        if had_active {
            self.active.retain(|_, active| active.file_id != file_id);
        }
        let had_pending = self
            .pending
            .iter()
            .any(|pending| pending.file_id == file_id);
        if had_pending {
            self.pending.retain(|pending| pending.file_id != file_id);
        }
        self.paused.remove(&file_id);
        if !had_active && !had_pending {
            return None;
        }
        Some(typed_request(td::cancel_download_file(file_id, false)))
    }

    /// 收敛某个作用域的「兴趣集合」：不在 `keep` 里的下载立即出队。
    ///
    /// - 还没发出（pending）：直接从本地队列丢弃，不会再交给 TDLib；
    /// - 已经发出（active）：返回 `cancelDownloadFile(only_if_pending=true)`，由调用方
    ///   发给 TDLib —— TDLib 内部还没开始的会撤掉，已经开始的保持（只丢弃本地跟踪，
    ///   重新可见时会重新 `downloadFile` 续传，完成仍由 `updateFile` 落到文件状态）；
    /// - 其它作用域（General）完全不动：表情面板滚动不能误伤头像 / 媒体下载。
    pub fn reduce_scope(
        &mut self,
        scope: DownloadScope,
        keep: &HashSet<i32>,
        now: f64,
    ) -> Vec<Value> {
        self.now = now;
        self.pending
            .retain(|pending| pending.scope != scope || keep.contains(&pending.file_id));
        let mut canceled: Vec<(i32, String)> = self
            .active
            .iter()
            .filter(|(_, active)| active.scope == scope && !keep.contains(&active.file_id))
            .map(|(token, active)| (active.file_id, token.clone()))
            .collect();
        canceled.sort_unstable();
        let mut out = Vec::with_capacity(canceled.len());
        for (file_id, token) in canceled {
            self.active.remove(&token);
            self.paused.remove(&file_id);
            out.push(typed_request(td::cancel_download_file(file_id, true)));
        }
        out
    }

    /// 取消当前全部排队 / 进行中的下载（下载管理器「取消全部」）。
    pub fn cancel_all(&mut self) -> Vec<Value> {
        let mut ids: Vec<i32> = self.active.values().map(|active| active.file_id).collect();
        ids.extend(self.pending.iter().map(|pending| pending.file_id));
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter()
            .filter_map(|file_id| self.cancel_download(file_id))
            .collect()
    }

    /// 从「最近完成」列表里移除一条（只动列表，不删本地文件）。
    pub fn dismiss_completed(&mut self, file_id: i32) -> bool {
        let before = self.completed.len();
        self.completed.retain(|item| item.file_id != file_id);
        self.completed.len() != before
    }

    /// 清空「最近完成」列表；返回清掉的条目数。
    pub fn clear_completed(&mut self) -> usize {
        let count = self.completed.len();
        self.completed.clear();
        count
    }

    pub fn download_pending_len(&self) -> usize {
        self.pending.len()
    }

    pub fn download_active_len(&self) -> usize {
        self.active.len()
    }

    pub fn sent_total(&self) -> u64 {
        self.sent_total
    }

    /// 正在排队 / 下载中的文件 → (已下载字节, 总字节)。
    ///
    /// 给消息里的视频 / 文件格子画「0 KB/242.4 MB」进度用：只看当前会话的下载
    /// 队列，不读磁盘、不发请求；总字节来自 TDLib 回包里的 `file.size`。
    pub fn progress_snapshot(&self) -> HashMap<i32, (i64, i64)> {
        let mut out = HashMap::new();
        for pending in &self.pending {
            let size = self
                .metadata
                .get(&pending.file_id)
                .map(|meta| meta.size)
                .unwrap_or(0);
            out.insert(pending.file_id, (0, size));
        }
        for active in self.active.values() {
            let size = self
                .metadata
                .get(&active.file_id)
                .map(|meta| meta.size)
                .unwrap_or(0);
            out.insert(active.file_id, (active.downloaded, size));
        }
        out
    }

    pub fn completed_total(&self) -> u64 {
        self.completed_total
    }

    /// 供 `RequestQueue::expire` 每帧调用：把卡死的 active 转成退避重试。
    pub fn reap_timeouts(&mut self, now: f64) {
        self.now = now;
        self.reap(now);
    }

    fn push_completed(&mut self, file_id: i32, downloaded: i64, attempts: u32) {
        let metadata = self.metadata.get(&file_id).cloned().unwrap_or_default();
        self.completed.push_front(DownloadItemSnapshot {
            file_id,
            status: "completed".to_owned(),
            file_name: if metadata.file_name.is_empty() {
                format!("file-{file_id}")
            } else {
                metadata.file_name
            },
            size: metadata.size,
            downloaded,
            speed: 0.0,
            path: metadata.path,
            attempts,
            ready_at: self.now,
        });
        while self.completed.len() > 200 {
            self.completed.pop_back();
        }
    }

    /// 下载管理面板的真实单文件快照：active + pending/retry + 最近完成。
    pub fn snapshot(&self) -> Vec<DownloadItemSnapshot> {
        let mut items = Vec::new();
        for active in self.active.values() {
            let metadata = self
                .metadata
                .get(&active.file_id)
                .cloned()
                .unwrap_or_default();
            items.push(DownloadItemSnapshot {
                file_id: active.file_id,
                status: if self.paused.contains(&active.file_id) {
                    "paused".to_owned()
                } else {
                    "active".to_owned()
                },
                file_name: if metadata.file_name.is_empty() {
                    format!("file-{}", active.file_id)
                } else {
                    metadata.file_name
                },
                size: metadata.size,
                downloaded: active.downloaded,
                speed: active.speed,
                path: metadata.path,
                attempts: active.attempts,
                ready_at: 0.0,
            });
        }
        for pending in &self.pending {
            let metadata = self
                .metadata
                .get(&pending.file_id)
                .cloned()
                .unwrap_or_default();
            items.push(DownloadItemSnapshot {
                file_id: pending.file_id,
                status: if pending.attempts > 0 && pending.ready_at > self.now {
                    "failed".to_owned()
                } else {
                    "pending".to_owned()
                },
                file_name: if metadata.file_name.is_empty() {
                    format!("file-{}", pending.file_id)
                } else {
                    metadata.file_name
                },
                size: metadata.size,
                downloaded: 0,
                speed: 0.0,
                path: metadata.path,
                attempts: pending.attempts,
                ready_at: pending.ready_at,
            });
        }
        items.extend(self.completed.iter().cloned());
        items
    }

    /// 立即重试一个正在退避的排队文件；active 与未知文件返回 false。
    pub fn retry_download(&mut self, file_id: i32, now: f64) -> bool {
        self.now = now;
        if let Some(pending) = self
            .pending
            .iter_mut()
            .find(|pending| pending.file_id == file_id)
        {
            pending.ready_at = now;
            true
        } else {
            false
        }
    }

    pub fn reset(&mut self) {
        self.pending.clear();
        self.active.clear();
        self.paused.clear();
        self.metadata.clear();
        self.completed.clear();
        self.seq = 0;
        self.now = 0.0;
        self.sent_total = 0;
        self.completed_total = 0;
    }

    fn reap(&mut self, now: f64) {
        let mut stale = Vec::new();
        let paused = &self.paused;
        for (token, active) in self.active.iter_mut() {
            // 用户主动暂停的下载本来就不推进度：不能当成「卡死」重排，
            // 否则暂停 15s 后会被自动续传。恢复后从当前时刻重新计时。
            if paused.contains(&active.file_id) {
                active.last_progress = now;
                active.progressed = false;
                continue;
            }
            if active.progressed {
                active.last_progress = now;
                active.progressed = false;
            }
            // now 回拨（测试/系统时间）时不做超时判定，避免误杀。
            if now >= active.last_progress && now - active.last_progress >= DOWNLOAD_TIMEOUT_SECS {
                stale.push(token.clone());
            }
        }
        for token in stale {
            self.retry_active(&token, now);
        }
    }

    fn retry_active(&mut self, token: &str, now: f64) {
        if let Some(active) = self.active.remove(token) {
            self.requeue(active, now);
        }
    }

    fn requeue(&mut self, active: ActiveDownload, now: f64) {
        let attempts = active.attempts.saturating_add(1);
        let ready_at = now + retry_delay(attempts);

        // 理论上单飞不会出现同 file_id 的 pending；真出现就合并，取更高优先级
        // 与更晚的退避时间，避免重复发送。
        if let Some(existing) = self
            .pending
            .iter_mut()
            .find(|pending| pending.file_id == active.file_id)
        {
            if active.priority < existing.priority {
                existing.priority = active.priority;
            }
            existing.attempts = existing.attempts.max(attempts);
            existing.ready_at = existing.ready_at.max(ready_at);
            return;
        }

        if !self.make_pending_room(active.priority) {
            return;
        }
        self.seq = self.seq.saturating_add(1);
        self.pending.push(PendingDownload {
            file_id: active.file_id,
            priority: active.priority,
            scope: active.scope,
            seq: self.seq,
            attempts,
            ready_at,
        });
    }

    /// 重试入队时若排队已满，只允许挤掉优先级更低且入队更晚的条目；
    /// 挤不掉就放弃这次重试，绝不突破硬上限。
    fn make_pending_room(&mut self, priority: Priority) -> bool {
        if self.pending.len() < DOWNLOAD_PENDING_MAX {
            return true;
        }
        let victim = self
            .pending
            .iter()
            .enumerate()
            .filter(|(_, pending)| pending.priority > priority)
            .max_by_key(|(_, pending)| (pending.priority, pending.seq))
            .map(|(index, _)| index);
        match victim {
            Some(index) => {
                self.pending.remove(index);
                true
            }
            None => false,
        }
    }

    fn reset_file(&mut self, file_id: i32) {
        self.active.retain(|_, active| active.file_id != file_id);
        self.pending.retain(|pending| pending.file_id != file_id);
        self.metadata.remove(&file_id);
        self.completed.retain(|item| item.file_id != file_id);
    }
}

fn td_priority(priority: Priority) -> u32 {
    // TDLib 的 priority 是 1..=32，越大越先下。
    match priority {
        Priority::High => 32,
        Priority::Normal => 16,
        Priority::Low => 8,
    }
}

/// 把 typed 请求转成下游仍接收的 JSON。
///
/// TODO(typed-api): 下载调度器与 RequestQueue::drain_downloads 的 Vec<Value> 契约
/// 属于跨文件约定，签名牵连到 scope 外的队列/调用方；这里先在内部构造 typed
/// 再序列化回 Value，等队列整体迁移后可以直接返回 TdRequest。
fn typed_request(request: impl Into<crate::tdlib::api::TdRequest>) -> Value {
    request.into().into_value()
}

fn retry_delay(attempts: u32) -> f64 {
    let exponent = attempts.saturating_sub(1).min(16) as i32;
    (DOWNLOAD_RETRY_BASE_SECS * 2f64.powi(exponent)).min(DOWNLOAD_RETRY_MAX_SECS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file_value(
        token: &str,
        file_id: i32,
        unique_id: &str,
        downloaded: i64,
        completed: bool,
    ) -> Value {
        let file = json!({
            "id": file_id,
            "size": 100,
            "expected_size": 100,
            "remote": { "id": format!("remote-{file_id}"), "unique_id": unique_id },
            "local": {
                "downloaded_size": downloaded,
                "is_downloading_completed": completed,
                "is_downloading_active": !completed,
            },
        });
        if token.is_empty() {
            json!({ "@type": "updateFile", "file": file })
        } else {
            let mut value = file;
            value["@type"] = json!("file");
            value["@extra"] = json!(token);
            value
        }
    }

    fn token_of(request: &Value) -> String {
        request
            .get("@extra")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn snapshot_reports_real_metadata_progress_and_completion() {
        let mut scheduler = DownloadScheduler::new();
        scheduler.request_download(7, Priority::Normal, 0.0);
        let sent = scheduler.drain_downloads(0.0, 8);
        let token = token_of(&sent[0]);
        let mut update = file_value(&token, 7, "u7", 40, false);
        update["local"]["path"] = json!("C:/tdeeeg/downloads/example.bin");
        scheduler.observe_download(&update);
        let active = scheduler
            .snapshot()
            .into_iter()
            .find(|item| item.status == "active")
            .unwrap();
        assert_eq!(active.file_name, "example.bin");
        assert_eq!(active.size, 100);
        assert_eq!(active.downloaded, 40);
        assert_eq!(active.path, "C:/tdeeeg/downloads/example.bin");

        let mut complete = file_value(&token, 7, "u7", 100, true);
        complete["local"]["path"] = json!("C:/tdeeeg/downloads/example.bin");
        scheduler.observe_download(&complete);
        let completed = scheduler
            .snapshot()
            .into_iter()
            .find(|item| item.status == "completed")
            .unwrap();
        assert_eq!(completed.file_name, "example.bin");
        assert_eq!(completed.downloaded, 100);
        assert_eq!(scheduler.completed_total(), 1);
    }

    #[test]
    fn dedupes_single_flight() {
        let mut scheduler = DownloadScheduler::new();
        assert!(scheduler.request_download(7, Priority::Low, 0.0));
        assert!(!scheduler.request_download(7, Priority::High, 0.0));
        assert_eq!(scheduler.download_pending_len(), 1);

        let sent = scheduler.drain_downloads(0.0, 8);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["file_id"], json!(7));
        assert_eq!(scheduler.download_active_len(), 1);
        assert_eq!(scheduler.download_pending_len(), 0);

        // 正在下载：不重复发，但把 High 记下来（重试时生效）。
        assert!(!scheduler.request_download(7, Priority::High, 0.0));
        assert!(scheduler.drain_downloads(0.0, 8).is_empty());
        assert_eq!(scheduler.download_active_len(), 1);

        // 完成之后才允许重新请求。
        let token = token_of(&sent[0]);
        scheduler.observe_download(&file_value(&token, 7, "u7", 100, true));
        assert_eq!(scheduler.download_active_len(), 0);
        assert!(scheduler.request_download(7, Priority::High, 1.0));
    }

    #[test]
    fn drains_by_priority() {
        let mut scheduler = DownloadScheduler::new();
        scheduler.request_download(1, Priority::Low, 0.0);
        scheduler.request_download(2, Priority::Normal, 0.0);
        scheduler.request_download(3, Priority::High, 0.0);
        scheduler.request_download(4, Priority::Normal, 0.0);

        let sent = scheduler.drain_downloads(0.0, 8);
        let order: Vec<i64> = sent
            .iter()
            .map(|request| request["file_id"].as_i64().unwrap_or_default())
            .collect();
        assert_eq!(order, vec![3, 2, 4, 1]);
    }

    #[test]
    fn pending_priority_upgrade_reorders_without_duplication() {
        let mut scheduler = DownloadScheduler::new();
        assert!(scheduler.request_download(1, Priority::Low, 0.0));
        assert!(scheduler.request_download(2, Priority::Normal, 0.0));
        // 同一 file_id 再请求只升级优先级，不产生第二条。
        assert!(!scheduler.request_download(1, Priority::High, 0.0));
        assert_eq!(scheduler.download_pending_len(), 2);

        let sent = scheduler.drain_downloads(0.0, 8);
        let order: Vec<i64> = sent
            .iter()
            .map(|request| request["file_id"].as_i64().unwrap_or_default())
            .collect();
        assert_eq!(order, vec![1, 2]);
    }

    #[test]
    fn ignores_late_reply_from_old_token() {
        let mut scheduler = DownloadScheduler::new();
        scheduler.request_download(7, Priority::High, 0.0);
        let first = scheduler.drain_downloads(0.0, 8);
        let old_token = token_of(&first[0]);

        // 失败后重新排队，退避 1 秒，第二次尝试拿到新 token。
        scheduler.fail_download(&old_token, 1.0);
        assert_eq!(scheduler.download_pending_len(), 1);
        assert_eq!(scheduler.download_active_len(), 0);
        assert!(scheduler.drain_downloads(1.5, 8).is_empty());
        let second = scheduler.drain_downloads(2.0, 8);
        assert_eq!(second.len(), 1);
        let new_token = token_of(&second[0]);
        assert_ne!(old_token, new_token);

        // 旧 token 的「完成」迟到：必须无视，不能把新尝试清掉。
        scheduler.observe_download(&file_value(&old_token, 7, "u7", 100, true));
        assert_eq!(scheduler.download_active_len(), 1);
        assert_eq!(scheduler.download_pending_len(), 0);

        // 当前 token 完成才真正结束。
        scheduler.observe_download(&file_value(&new_token, 7, "u7", 100, true));
        assert_eq!(scheduler.download_active_len(), 0);
    }

    #[test]
    fn enforces_active_cap_and_small_batches() {
        let mut scheduler = DownloadScheduler::new();
        for file_id in 1..=20 {
            assert!(scheduler.request_download(file_id, Priority::High, 0.0));
        }

        let first = scheduler.drain_downloads(0.0, 100);
        assert_eq!(first.len(), DOWNLOAD_BATCH_MAX);
        assert_eq!(scheduler.download_active_len(), 4);
        let second = scheduler.drain_downloads(0.0, 100);
        assert_eq!(second.len(), DOWNLOAD_BATCH_MAX);
        assert_eq!(scheduler.download_active_len(), DOWNLOAD_ACTIVE_MAX);
        assert!(scheduler.drain_downloads(0.0, 100).is_empty());
        assert_eq!(scheduler.download_pending_len(), 12);

        // 每次尝试的 token 都唯一，才能分辨迟到的旧回复。
        let tokens: std::collections::HashSet<String> =
            first.iter().chain(second.iter()).map(token_of).collect();
        assert_eq!(tokens.len(), DOWNLOAD_ACTIVE_MAX);
    }

    #[test]
    fn retries_with_exponential_backoff() {
        let mut scheduler = DownloadScheduler::new();
        scheduler.request_download(1, Priority::High, 0.0);
        let first = scheduler.drain_downloads(0.0, 8);
        let mut token = token_of(&first[0]);

        scheduler.fail_download(&token, 10.0);
        assert_eq!(scheduler.download_pending_len(), 1);
        assert!(scheduler.drain_downloads(10.5, 8).is_empty());
        let second = scheduler.drain_downloads(11.0, 8);
        assert_eq!(second.len(), 1);
        token = token_of(&second[0]);

        // 第二次失败退避 2 秒。
        scheduler.fail_download(&token, 11.0);
        assert!(scheduler.drain_downloads(12.9, 8).is_empty());
        let third = scheduler.drain_downloads(13.0, 8);
        assert_eq!(third.len(), 1);
        token = token_of(&third[0]);

        // 第三次失败退避 4 秒。
        scheduler.fail_download(&token, 13.0);
        assert!(scheduler.drain_downloads(16.9, 8).is_empty());
        assert_eq!(scheduler.drain_downloads(17.0, 8).len(), 1);
    }

    #[test]
    fn stalled_active_times_out_and_retries() {
        let mut scheduler = DownloadScheduler::new();
        scheduler.request_download(1, Priority::Normal, 0.0);
        let sent = scheduler.drain_downloads(0.0, 8);
        let token = token_of(&sent[0]);

        // 没到超时：仍然 active。
        assert!(scheduler.drain_downloads(14.9, 8).is_empty());
        assert_eq!(scheduler.download_active_len(), 1);

        // 刚好超时：转为退避重试，本帧不立即重发。
        assert!(scheduler
            .drain_downloads(DOWNLOAD_TIMEOUT_SECS, 8)
            .is_empty());
        assert_eq!(scheduler.download_active_len(), 0);
        assert_eq!(scheduler.download_pending_len(), 1);

        // 旧 token 已经失效。
        scheduler.observe_download(&file_value(&token, 1, "u1", 30, true));
        assert_eq!(scheduler.download_active_len(), 0);
        assert_eq!(scheduler.download_pending_len(), 1);

        let retry = scheduler.drain_downloads(DOWNLOAD_TIMEOUT_SECS + 1.0, 8);
        assert_eq!(retry.len(), 1);
        assert_ne!(token, token_of(&retry[0]));
    }

    #[test]
    fn observed_progress_defers_timeout() {
        let mut scheduler = DownloadScheduler::new();
        scheduler.request_download(1, Priority::High, 0.0);
        let sent = scheduler.drain_downloads(0.0, 8);
        let token = token_of(&sent[0]);

        scheduler.observe_download(&file_value(&token, 1, "u1", 10, false));
        // 14 秒时看到过进度：以这次 drain 为新的进度点。
        assert!(scheduler.drain_downloads(14.0, 8).is_empty());
        assert_eq!(scheduler.download_active_len(), 1);
        // 再 14 秒仍未到 15 秒。
        assert!(scheduler.drain_downloads(28.0, 8).is_empty());
        assert_eq!(scheduler.download_active_len(), 1);
        // 29 秒 = 15 秒无进度，重试。
        assert!(scheduler.drain_downloads(29.0, 8).is_empty());
        assert_eq!(scheduler.download_active_len(), 0);
        assert_eq!(scheduler.download_pending_len(), 1);
    }

    #[test]
    fn completes_and_cleans_up() {
        let mut scheduler = DownloadScheduler::new();
        scheduler.request_download(3, Priority::High, 0.0);
        let sent = scheduler.drain_downloads(0.0, 8);
        let token = token_of(&sent[0]);

        scheduler.observe_download(&file_value("", 3, "u3", 60, false));
        assert_eq!(scheduler.download_active_len(), 1);
        scheduler.observe_download(&file_value(&token, 3, "u3", 100, true));
        assert_eq!(scheduler.download_active_len(), 0);
        assert_eq!(scheduler.download_pending_len(), 0);
        assert_eq!(scheduler.completed_total(), 1);

        // 完成后再请求是全新一次尝试，token 不复用。
        assert!(scheduler.request_download(3, Priority::High, 1.0));
        let again = scheduler.drain_downloads(1.0, 8);
        assert_ne!(token, token_of(&again[0]));
    }

    #[test]
    fn cancel_all_clears_pending_and_active() {
        let mut scheduler = DownloadScheduler::new();
        assert!(scheduler.request_download(1, Priority::Normal, 0.0));
        assert!(scheduler.request_download(2, Priority::Normal, 0.0));
        let requests = scheduler.cancel_all();
        assert_eq!(requests.len(), 2);
        assert_eq!(scheduler.download_pending_len(), 0);

        assert!(scheduler.request_download(3, Priority::Normal, 1.0));
        let sent = scheduler.drain_downloads(1.0, 8);
        assert_eq!(sent.len(), 1);
        let requests = scheduler.cancel_all();
        assert_eq!(requests.len(), 1);
        assert_eq!(scheduler.download_active_len(), 0);
        assert!(scheduler.cancel_all().is_empty());
    }

    #[test]
    fn completed_list_supports_dismiss_and_clear() {
        let mut scheduler = DownloadScheduler::new();
        scheduler.request_download(7, Priority::Normal, 0.0);
        let sent = scheduler.drain_downloads(0.0, 8);
        let token = token_of(&sent[0]);
        scheduler.observe_download(&file_value(&token, 7, "u7", 100, true));
        assert_eq!(scheduler.snapshot().len(), 1);
        assert!(scheduler.dismiss_completed(7));
        assert!(!scheduler.dismiss_completed(7));
        assert!(scheduler.snapshot().is_empty());

        scheduler.request_download(8, Priority::Normal, 1.0);
        let sent = scheduler.drain_downloads(1.0, 8);
        let token = token_of(&sent[0]);
        scheduler.observe_download(&file_value(&token, 8, "u8", 100, true));
        assert_eq!(scheduler.clear_completed(), 1);
        assert_eq!(scheduler.clear_completed(), 0);
        assert!(scheduler.snapshot().is_empty());
    }

    #[test]
    fn cancels_pending_and_active() {
        let mut scheduler = DownloadScheduler::new();
        assert!(scheduler.request_download(1, Priority::High, 0.0));
        let cancel = scheduler.cancel_download(1).expect("pending cancel");
        assert_eq!(cancel["@type"], json!("cancelDownloadFile"));
        assert_eq!(cancel["file_id"], json!(1));
        assert_eq!(scheduler.download_pending_len(), 0);
        assert!(scheduler.cancel_download(1).is_none());

        assert!(scheduler.request_download(2, Priority::Normal, 0.0));
        let sent = scheduler.drain_downloads(0.0, 8);
        let token = token_of(&sent[0]);
        assert!(scheduler.cancel_download(2).is_some());
        assert_eq!(scheduler.download_active_len(), 0);

        // 取消后迟到的完成回复不能再影响状态。
        scheduler.observe_download(&file_value(&token, 2, "u2", 100, true));
        assert_eq!(scheduler.download_active_len(), 0);
        assert_eq!(scheduler.completed_total(), 0);
        assert!(scheduler.request_download(2, Priority::Normal, 1.0));
    }

    #[test]
    fn paused_download_is_not_reaped_as_stale() {
        let mut scheduler = DownloadScheduler::new();
        assert!(scheduler.request_download(12, Priority::High, 0.0));
        let sent = scheduler.drain_downloads(0.0, 8);
        let token = token_of(&sent[0]);
        scheduler.observe_download(&file_value(&token, 12, "u12", 40, false));
        assert!(scheduler.set_paused(12, true).is_some());

        // 暂停超过超时阈值也不能重排（否则会偷偷续传、暂停键看起来失灵）。
        scheduler.reap_timeouts(DOWNLOAD_TIMEOUT_SECS * 2.0);
        assert_eq!(scheduler.download_active_len(), 1);
        assert!(scheduler.is_paused(12));

        // 恢复后从当前时刻重新计时；再过一个阈值才判死重排。
        assert!(scheduler.set_paused(12, false).is_some());
        scheduler.reap_timeouts(DOWNLOAD_TIMEOUT_SECS * 4.0);
        assert_eq!(scheduler.download_active_len(), 0);
    }

    #[test]
    fn resets_when_remote_unique_id_changes() {
        let mut scheduler = DownloadScheduler::new();
        scheduler.request_download(9, Priority::High, 0.0);
        let sent = scheduler.drain_downloads(0.0, 8);
        let token = token_of(&sent[0]);

        scheduler.observe_download(&file_value(&token, 9, "first", 10, false));
        assert_eq!(scheduler.download_active_len(), 1);

        // 同一 file_id 的 remote.unique_id 变了：旧状态全部作废。
        scheduler.observe_download(&file_value("", 9, "second", 10, false));
        assert_eq!(scheduler.download_active_len(), 0);
        assert_eq!(scheduler.download_pending_len(), 0);

        // 旧 token 的回复同样不能复活它。
        scheduler.observe_download(&file_value(&token, 9, "first", 100, true));
        assert_eq!(scheduler.download_active_len(), 0);

        assert!(scheduler.request_download(9, Priority::High, 1.0));
        assert_eq!(scheduler.drain_downloads(1.0, 8).len(), 1);
    }

    #[test]
    fn enforces_pending_limit() {
        let mut scheduler = DownloadScheduler::new();
        for file_id in 0..DOWNLOAD_PENDING_MAX {
            assert!(scheduler.request_download(file_id as i32, Priority::Low, 0.0));
        }
        assert_eq!(scheduler.download_pending_len(), DOWNLOAD_PENDING_MAX);

        // 硬上限：新文件被拒绝；已经在排队的文件仍然可以升级优先级。
        assert!(!scheduler.request_download(999_999, Priority::High, 0.0));
        assert!(!scheduler.request_download(0, Priority::High, 0.0));
        assert_eq!(scheduler.download_pending_len(), DOWNLOAD_PENDING_MAX);

        // 发出一些以后又腾出位置。
        assert_eq!(scheduler.drain_downloads(0.0, 8).len(), DOWNLOAD_BATCH_MAX);
        assert!(scheduler.request_download(999_999, Priority::High, 0.0));
    }

    #[test]
    fn error_reply_retries_current_token_only() {
        let mut scheduler = DownloadScheduler::new();
        scheduler.request_download(5, Priority::Normal, 0.0);
        let sent = scheduler.drain_downloads(0.0, 8);
        let token = token_of(&sent[0]);

        let error = json!({ "@type": "error", "code": 400, "message": "nope", "@extra": token });
        scheduler.observe_download(&error);
        assert_eq!(scheduler.download_active_len(), 0);
        assert_eq!(scheduler.download_pending_len(), 1);
        assert!(scheduler.drain_downloads(0.5, 8).is_empty());
        assert_eq!(scheduler.drain_downloads(1.0, 8).len(), 1);

        // 旧 token 的错误迟到：无副作用。
        scheduler.observe_download(&error);
        assert_eq!(scheduler.download_active_len(), 1);
        assert_eq!(scheduler.download_pending_len(), 0);
    }

    #[test]
    fn unknown_token_failure_is_ignored() {
        let mut scheduler = DownloadScheduler::new();
        scheduler.request_download(1, Priority::High, 0.0);
        let sent = scheduler.drain_downloads(0.0, 8);
        scheduler.fail_download("dl:not-current", 1.0);
        assert_eq!(scheduler.download_active_len(), 1);
        assert_eq!(scheduler.download_pending_len(), 0);
        assert_eq!(token_of(&sent[0]).is_empty(), false);
    }

    /// JSON 文件回复（进度 / unique_id 变化 / 完成）驱动下载状态机。
    #[test]
    fn file_updates_drive_download_state_machine() {
        fn schema_file(file_id: i32, unique_id: &str, downloaded: i64, completed: bool) -> Value {
            json!({
                "@type": "file",
                "id": file_id,
                "size": 100,
                "expected_size": 100,
                "local": {
                    "@type": "localFile",
                    "path": "",
                    "can_be_downloaded": true,
                    "can_be_deleted": false,
                    "is_downloading_active": !completed,
                    "is_downloading_completed": completed,
                    "download_offset": 0,
                    "downloaded_prefix_size": 0,
                    "downloaded_size": downloaded,
                },
                "remote": {
                    "@type": "remoteFile",
                    "id": format!("remote-{file_id}"),
                    "unique_id": unique_id,
                    "is_uploading_active": false,
                    "is_uploading_completed": true,
                    "uploaded_size": 100,
                },
            })
        }

        let mut scheduler = DownloadScheduler::new();
        scheduler.request_download(7, Priority::High, 0.0);
        let token = token_of(&scheduler.drain_downloads(0.0, 8)[0]);

        // 进度：updateFile 里的 file 对象直接更新 downloaded / progressed。
        let progress = json!({
            "@type": "updateFile",
            "file": schema_file(7, "u7", 40, false)
        });
        scheduler.observe_download(&progress);
        assert_eq!(scheduler.active[&token].downloaded, 40);
        assert!(scheduler.active[&token].progressed);

        // remote.unique_id 变化：作废该文件的下载状态。
        let changed = json!({
            "@type": "updateFile",
            "file": schema_file(7, "u8", 40, false)
        });
        scheduler.observe_download(&changed);
        assert_eq!(scheduler.download_active_len(), 0);
        assert_eq!(scheduler.download_pending_len(), 0);

        // 完成：清理 active 并累加 completed_total。
        scheduler.request_download(7, Priority::High, 1.0);
        let _token = token_of(&scheduler.drain_downloads(1.0, 8)[0]);
        let done = json!({
            "@type": "updateFile",
            "file": schema_file(7, "u8", 100, true)
        });
        scheduler.observe_download(&done);
        assert_eq!(scheduler.download_active_len(), 0);
        assert_eq!(scheduler.completed_total(), 1);

        // 同一份完成回复重复到达不再改变状态。
        scheduler.observe_download(&done);
        assert_eq!(scheduler.completed_total(), 1);
    }

    /// 作用域收敛：未发出的排队直接丢，已发出的只让 TDLib 撤销「还没开始」的，
    /// 其它作用域的下载完全不动。
    #[test]
    fn scope_reduction_drops_pending_and_cancels_only_unwanted() {
        let mut scheduler = DownloadScheduler::new();
        // 其它作用域：头像下载，不能被表情面板的滚动误伤。
        assert!(scheduler.request_download(90, Priority::Normal, 0.0));
        // 表情作用域：1、2 可见，3 不可见。
        for file_id in [1, 2, 3] {
            assert!(scheduler.request_download_scoped(
                file_id,
                Priority::Normal,
                0.0,
                DownloadScope::EmojiMedia
            ));
        }
        assert_eq!(scheduler.drain_downloads(0.0, 4).len(), 4);

        let keep: HashSet<i32> = [2].into_iter().collect();
        let cancels = scheduler.reduce_scope(DownloadScope::EmojiMedia, &keep, 0.5);
        // 1、3 已经交给 TDLib：请求带 only_if_pending=true（没开始才撤，已开始的不打断）。
        assert_eq!(cancels.len(), 2);
        for cancel in &cancels {
            assert_eq!(cancel["@type"], json!("cancelDownloadFile"));
            assert_eq!(cancel["only_if_pending"], json!(true));
        }
        // 2 与其它作用域的 90 仍在下载。
        let active_ids: HashSet<i32> = scheduler
            .active
            .values()
            .map(|active| active.file_id)
            .collect();
        assert_eq!(active_ids, [2, 90].into_iter().collect());
        assert_eq!(scheduler.download_pending_len(), 0);

        // 还没发出的排队同样按作用域丢弃；其它作用域已排队的保留。
        assert!(scheduler.request_download(91, Priority::Low, 0.6));
        assert!(scheduler.request_download_scoped(
            4,
            Priority::Low,
            0.6,
            DownloadScope::EmojiMedia
        ));
        assert_eq!(scheduler.download_pending_len(), 2);
        // 仍在视口里的 2 不能被误撤：同一 keep 再收敛一次只会丢掉新排队的 4。
        let keep: HashSet<i32> = [2].into_iter().collect();
        let cancels = scheduler.reduce_scope(DownloadScope::EmojiMedia, &keep, 0.7);
        assert!(cancels.is_empty());
        assert_eq!(scheduler.download_pending_len(), 1);
        assert!(scheduler
            .pending
            .iter()
            .all(|pending| pending.file_id == 91));
    }
}
