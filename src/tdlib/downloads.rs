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

    /// 正在失败退避、等待自动重试的文件 id（错误回复 / 卡死超时后）。
    ///
    /// 消息卡片据此把「下载中」切到「下载失败」，而不是只等本地 45 秒兜底超时。
    pub fn failed_download_ids(&self) -> HashSet<i32> {
        self.pending
            .iter()
            .filter(|pending| pending.attempts > 0 && pending.ready_at > self.now)
            .map(|pending| pending.file_id)
            .collect()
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
