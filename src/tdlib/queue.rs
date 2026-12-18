//! TDLib 请求调度：去重、优先级、每帧预算、超时回收。
//!
//! 一次界面刷新会牵出一大批小请求（每个可见头像一个
//! `downloadFile`、每个消息发送者一个 `getUser`、会话列表翻页一个 `loadChats`）。
//! 这些请求交给聚合器统一排队，按优先级与并发上限发出去，同一个 key
//! 只留一个；这里用同样的模型，只是没有独立的 dispatcher 线程——UI 线程每帧按
//! 预算把队首的请求发出去即可。
//!
//! - **key 去重**：key 相同的请求在飞行中（或已在队列里）时不再重复入队，
//!   例如 `getUser:123` / `downloadFile:456` / `getChatHistory:789`。
//! - **优先级**：High（当前可见的会话头像 / 打开的资料页 / 正在看的消息）>
//!   Normal（列表后台补全、通讯录详情）> Low（预取、空闲才发）。
//! - **每帧预算**：每帧最多发出 `budget` 条，避免一次 500 个 `getUser` 把
//!   UI 线程（以及 TDLib 的请求队列）堵住。
//! - **超时回收**：请求 15 秒没有响应（`@extra` 没回来）就清掉，避免永久去重。
//!
//! 登录 / 代理 / 授权态这类必须立刻生效的请求**不走**这里，仍然直接 `send`。

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use super::api::TdRequest;
use super::downloads::{DownloadScheduler, DownloadScope};

/// 请求优先级（数值越小越先发）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// 当前屏幕上可见、用户马上要看的数据。
    High,
    /// 列表 / 通讯录的后台补全。
    Normal,
    /// 预取，空闲时再发。
    Low,
}

/// 请求多久没响应就从「飞行中」里摘掉（秒）。
const TIMEOUT_SECS: f64 = 15.0;

/// 通用请求排队硬上限。
///
/// 冷启动时可能一次涌进几百个 `getUser` / `getChat`；上限只是防止失控，
/// 正常界面负载远低于它。满了以后新 key 直接拒绝（同 key 仍可升级优先级）。
pub const PENDING_LIMIT: usize = 1024;

#[derive(Debug)]
struct Pending {
    priority: Priority,
    seq: u64,
    key: String,
    request: TdRequest,
}

/// 一帧要发出的请求（由 `App::ui` 开头统一 drain）。
#[derive(Debug, Default)]
pub struct RequestQueue {
    pending: Vec<Pending>,
    /// key → 发出去的单调时刻（用于超时回收）。
    ///
    /// 不用界面帧时钟：帧时钟来自窗口 epoch，主界面静态时不一定推进，
    /// 会让超时回收失效、请求永久占着去重槽。
    inflight: HashMap<String, std::time::Instant>,
    /// 下载走的独立调度器（seq token，不占用上面的字符串 key 去重槽）。
    downloads: DownloadScheduler,
    /// 上传任务跟踪（只认本进程刚发的附件，见 `tdlib::uploads`）。
    uploads: crate::tdlib::uploads::UploadTracker,
    seq: u64,
    sent_total: u64,
}

impl RequestQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// 入队。key 相同且仍在队列/飞行中时返回 `false`（调用方不必再管）。
    ///
    /// `@extra` 会被写成 key，响应回来时按它 `done()`。同一个 key 再次入队时
    /// 只把优先级往上调（数值更小），不会产生第二条、也不改 `@extra`。
    /// 排队达到 `PENDING_LIMIT` 后新 key 一律拒绝（硬上限）。
    pub fn push(&mut self, key: String, priority: Priority, request: impl Into<TdRequest>) -> bool {
        if let Some(existing) = self.pending.iter_mut().find(|p| p.key == key) {
            if priority < existing.priority {
                existing.priority = priority;
            }
            return false;
        }
        if self.inflight.contains_key(&key) {
            return false;
        }
        if self.pending.len() >= PENDING_LIMIT {
            return false;
        }
        let mut request = request.into();
        // @extra 是请求去重/匹配响应的 key：typed 请求也在这里补上。
        if let Value::Object(map) = request.value_mut() {
            map.insert("@extra".to_owned(), Value::String(key.clone()));
        } else {
            return false;
        }
        self.seq += 1;
        self.pending.push(Pending {
            priority,
            seq: self.seq,
            key,
            request,
        });
        true
    }

    /// 判断 key 是否仍在 pending 或 inflight 中。
    pub fn contains(&self, key: &str) -> bool {
        self.pending.iter().any(|pending| pending.key == key) || self.inflight.contains_key(key)
    }

    /// 响应回来：解除去重。返回该 key 是否真的在飞行中。
    pub fn done(&mut self, key: &str) -> bool {
        self.inflight.remove(key).is_some()
    }

    /// 一次取出最多 `budget` 条（按优先级 + 入队顺序），并标记为飞行中。
    pub fn drain(&mut self, now: f64, budget: usize) -> Vec<TdRequest> {
        let budget = budget.max(1);
        let n = self.pending.len().min(budget);
        if n == 0 {
            return Vec::new();
        }
        self.pending.sort_by_key(|p| (p.priority, p.seq));
        let drained: Vec<Pending> = self.pending.drain(..n).collect();
        let mut out = Vec::with_capacity(n);
        let _ = now;
        for pending in drained {
            self.inflight.insert(pending.key, std::time::Instant::now());
            self.sent_total = self.sent_total.saturating_add(1);
            out.push(pending.request);
        }
        out
    }

    /// 回收超时请求，并返回过期的 queue key 供调用方处理失败状态。
    pub fn expire(&mut self, now: f64) -> Vec<String> {
        let limit = std::time::Duration::from_secs_f64(TIMEOUT_SECS);
        let mut expired = Vec::new();
        self.inflight.retain(|key, sent| {
            if sent.elapsed() < limit {
                true
            } else {
                expired.push(key.clone());
                false
            }
        });
        self.downloads.reap_timeouts(now);
        expired
    }

    /// 还有待发 / 飞行中的 API 请求（不含下载）：界面据此保持高帧率，
    /// 否则静态主界面停帧后，TDLib 的响应回来也没人处理（消息卡在「加载中」）。
    pub fn has_requests(&self) -> bool {
        !self.pending.is_empty() || !self.inflight.is_empty()
    }

    /// 还有下载任务（排队 + 进行中）：只需要低频刷新进度。
    ///
    /// 和 has_requests 分开：资料页一次会排几十个封面 / 贴纸下载，下载在飞不代表
    /// 资料页滚动就明显卡。
    pub fn has_downloads(&self) -> bool {
        self.downloads.download_pending_len() != 0 || self.downloads.download_active_len() != 0
    }

    #[cfg(test)]
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    #[cfg(test)]
    pub fn inflight_len(&self) -> usize {
        self.inflight.len()
    }

    /// 请求下载文件（单飞 + 优先级 + 硬上限）。返回是否新入队。
    ///
    /// 这是新下载 API 的入口：它使用独立的 seq token，不写 legacy 字符串 key。
    pub fn request_download(&mut self, file_id: i32, priority: Priority, now: f64) -> bool {
        self.downloads.request_download(file_id, priority, now)
    }

    /// 同 [`Self::request_download`]，带作用域标签（表情面板用 `EmojiMedia`）。
    pub fn request_download_scoped(
        &mut self,
        file_id: i32,
        priority: Priority,
        now: f64,
        scope: DownloadScope,
    ) -> bool {
        self.downloads
            .request_download_scoped(file_id, priority, now, scope)
    }

    /// 收敛某个作用域的下载兴趣集合；返回要发给 TDLib 的 `cancelDownloadFile`。
    pub fn reduce_download_scope(
        &mut self,
        scope: DownloadScope,
        keep: &HashSet<i32>,
        now: f64,
    ) -> Vec<Value> {
        self.downloads.reduce_scope(scope, keep, now)
    }

    /// 取本帧要发的 `downloadFile`（小批量 + active 上限内）。
    pub fn drain_downloads(&mut self, now: f64, budget: usize) -> Vec<Value> {
        self.downloads.drain_downloads(now, budget)
    }

    /// 正在进行 / 排队中的下载进度快照（file_id → (已下载, 总大小)）。
    pub fn download_progress_snapshot(&self) -> HashMap<i32, (i64, i64)> {
        self.downloads.progress_snapshot()
    }

    /// 消费下载相关的 `file` / `updateFile` / `error`。
    pub fn observe_download(&mut self, update: &Value) {
        self.downloads.observe_download(update);
    }

    /// 当前下载 token 失败（错误回复 / 发送失败）→ 指数退避重试。
    pub fn fail_download(&mut self, token: &str, now: f64) {
        self.downloads.fail_download(token, now);
    }

    /// 取消下载并返回要发给 TDLib 的 `cancelDownloadFile`。
    pub fn retry_download(&mut self, file_id: i32, now: f64) -> bool {
        self.downloads.retry_download(file_id, now)
    }

    /// 暂停 / 继续一个正在下载的文件（`toggleDownloadIsPaused`）。
    pub fn set_download_paused(&mut self, file_id: i32, paused: bool) -> Option<Value> {
        self.downloads.set_paused(file_id, paused)
    }

    /// 该下载是否处于暂停态。
    pub fn download_is_paused(&self, file_id: i32) -> bool {
        self.downloads.is_paused(file_id)
    }

    pub fn cancel_download(&mut self, file_id: i32) -> Option<Value> {
        self.downloads.cancel_download(file_id)
    }

    /// 取消全部下载；返回要逐条发出的 `cancelDownloadFile`。
    pub fn cancel_all_downloads(&mut self) -> Vec<Value> {
        self.downloads.cancel_all()
    }

    /// 从下载管理器的「最近完成」列表移除一条（不删本地文件）。
    pub fn dismiss_completed_download(&mut self, file_id: i32) -> bool {
        self.downloads.dismiss_completed(file_id)
    }

    /// 清空下载管理器的「最近完成」列表。
    pub fn clear_completed_downloads(&mut self) -> usize {
        self.downloads.clear_completed()
    }

    pub fn download_pending_len(&self) -> usize {
        self.downloads.download_pending_len()
    }

    pub fn download_active_len(&self) -> usize {
        self.downloads.download_active_len()
    }

    /// 发送附件时登记：等对应的 `updateFile` 按本地路径认领。
    pub fn register_upload(&mut self, path: &str, file_name: &str, chat_title: &str) {
        self.uploads.register(path, file_name, chat_title);
    }

    /// 消费一条 `file` 对象的上传状态（`updateFile.file` 或 `file` 回复）。
    pub fn observe_upload(&mut self, file: &Value, now: f64) {
        self.uploads.observe(file, now);
    }

    /// 从面板移出一条上传记录（TDLib 没有取消上传的 API，这里只删展示）。
    pub fn dismiss_upload(&mut self, file_id: i32) -> bool {
        self.uploads.dismiss(file_id)
    }

    /// 进行中的上传条数（面板副标题 / 侧栏角标用）。
    pub fn upload_active_len(&self) -> usize {
        self.uploads.active_len()
    }

    /// 只读访问下载调度器（诊断 / 测试）。
    pub fn downloads(&self) -> &DownloadScheduler {
        &self.downloads
    }

    /// 诊断快照：队列、下载与发送统计，不包含请求正文。
    pub fn snapshot(&self) -> Value {
        let pending: Vec<Value> = self
            .pending
            .iter()
            .map(|item| {
                json!({
                    "key": item.key,
                    "@type": item.request.name(),
                    "priority": format!("{:?}", item.priority),
                })
            })
            .collect();
        let inflight: Vec<String> = self.inflight.keys().cloned().collect();
        json!({
            "pending": pending,
            "inflight": inflight,
            "download_pending": self.downloads.download_pending_len(),
            "download_active": self.downloads.download_active_len(),
            "download_items": self.downloads.snapshot(),
            "download_completed_total": self.downloads.completed_total(),
            "sent_total": self.sent_total,
            "download_sent_total": self.downloads.sent_total(),
            "upload_items": self.uploads.snapshot(),
            "upload_active": self.uploads.active_len(),
        })
    }

    /// 重建 TDLib 客户端时清空全部状态。
    pub fn reset(&mut self) {
        self.pending.clear();
        self.inflight.clear();
        self.downloads.reset();
        self.uploads.reset();
        self.seq = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dedupes_inflight_and_pending() {
        let mut queue = RequestQueue::new();
        assert!(queue.push(
            "getUser:1".into(),
            Priority::Normal,
            json!({"@type": "getUser"})
        ));
        assert!(!queue.push(
            "getUser:1".into(),
            Priority::High,
            json!({"@type": "getUser"})
        ));
        let sent = queue.drain(0.0, 10);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].value()["@extra"], json!("getUser:1"));
        assert!(!queue.push(
            "getUser:1".into(),
            Priority::High,
            json!({"@type": "getUser"})
        ));
        assert!(queue.done("getUser:1"));
        assert!(queue.push(
            "getUser:1".into(),
            Priority::High,
            json!({"@type": "getUser"})
        ));
    }

    #[test]
    fn drains_by_priority_then_order() {
        let mut queue = RequestQueue::new();
        queue.push("low".into(), Priority::Low, json!({"@type": "a"}));
        queue.push("normal1".into(), Priority::Normal, json!({"@type": "b"}));
        queue.push("high".into(), Priority::High, json!({"@type": "c"}));
        queue.push("normal2".into(), Priority::Normal, json!({"@type": "d"}));
        let sent: Vec<String> = queue
            .drain(0.0, 10)
            .iter()
            .map(|request| {
                request.value()["@extra"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect();
        assert_eq!(sent, vec!["high", "normal1", "normal2", "low"]);
    }

    #[test]
    fn budget_limits_per_frame() {
        let mut queue = RequestQueue::new();
        for i in 0..10 {
            queue.push(format!("k{i}"), Priority::Normal, json!({"@type": "x"}));
        }
        assert_eq!(queue.drain(0.0, 4).len(), 4);
        assert_eq!(queue.pending_len(), 6);
        assert_eq!(queue.drain(1.0, 4).len(), 4);
    }

    #[test]
    fn contains_reports_pending_and_inflight_keys() {
        let mut queue = RequestQueue::new();
        queue.push("pending".into(), Priority::Normal, json!({"@type": "x"}));
        assert!(queue.contains("pending"));
        queue.drain(0.0, 1);
        assert!(queue.contains("pending"));
        queue.done("pending");
        assert!(!queue.contains("pending"));
    }

    #[test]
    fn expires_lost_requests() {
        let mut queue = RequestQueue::new();
        queue.push("k".into(), Priority::High, json!({"@type": "x"}));
        queue.drain(0.0, 1);
        let _ = queue.expire(1.0);
        assert_eq!(queue.inflight_len(), 1);
        // 把发出时刻往前拨，模拟超过 15 秒还没回包
        for sent in queue.inflight.values_mut() {
            *sent -= std::time::Duration::from_secs(60);
        }
        assert_eq!(queue.expire(60.0), vec!["k".to_owned()]);
        assert_eq!(queue.inflight_len(), 0);
    }

    #[test]
    fn upgrades_pending_priority() {
        let mut queue = RequestQueue::new();
        queue.push("a".into(), Priority::Normal, json!({"@type": "a"}));
        queue.push("b".into(), Priority::Normal, json!({"@type": "b"}));
        // 同一个 key 再次入队：只升级优先级，返回 false，@extra 仍是原 key。
        assert!(!queue.push("b".into(), Priority::High, json!({"@type": "b"})));
        let sent: Vec<String> = queue
            .drain(0.0, 10)
            .iter()
            .map(|request| {
                request.value()["@extra"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect();
        assert_eq!(sent, vec!["b", "a"]);
    }

    #[test]
    fn enforces_generic_pending_limit() {
        let mut queue = RequestQueue::new();
        for i in 0..PENDING_LIMIT {
            assert!(queue.push(format!("k{i}"), Priority::Low, json!({"@type": "x"})));
        }
        assert_eq!(queue.pending_len(), PENDING_LIMIT);
        assert!(!queue.push("overflow".into(), Priority::High, json!({"@type": "x"})));
        assert_eq!(queue.pending_len(), PENDING_LIMIT);
        // 已有的 key 仍可以升级优先级（不新增条目）。
        assert!(!queue.push("k0".into(), Priority::High, json!({"@type": "x"})));
        assert_eq!(queue.pending_len(), PENDING_LIMIT);
    }

    #[test]
    fn exposes_download_scheduler() {
        let mut queue = RequestQueue::new();
        assert!(queue.request_download(11, Priority::High, 0.0));
        assert!(!queue.request_download(11, Priority::Low, 0.0));
        let sent = queue.drain_downloads(0.0, 8);
        assert_eq!(sent.len(), 1);
        assert_eq!(queue.download_active_len(), 1);
        assert_eq!(queue.download_pending_len(), 0);

        let token = sent[0]["@extra"].as_str().unwrap_or_default().to_owned();
        queue.observe_download(&json!({
            "@type": "file",
            "id": 11,
            "local": { "downloaded_size": 10, "is_downloading_completed": true },
            "@extra": token,
        }));
        assert_eq!(queue.download_active_len(), 0);

        queue.request_download(12, Priority::Normal, 1.0);
        assert!(queue.cancel_download(12).is_some());
        assert_eq!(queue.download_pending_len(), 0);
        queue.reset();
        assert_eq!(queue.download_active_len(), 0);
        assert_eq!(queue.download_pending_len(), 0);
    }
}
