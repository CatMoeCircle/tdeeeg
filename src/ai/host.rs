//! AI 引擎线程与 UI 线程之间的宿主调用协议。
//!
//! 引擎（后台线程）跑完整一轮 agent 循环（模型请求 + 工具调用），但工具要读聊天数据、
//! 发 TDLib 请求、弹审核卡片、落盘历史 —— 这些只有 UI 线程能做。所以引擎通过
//! HostCall 同步请求 UI 线程，UI 每帧 drain 并把结果回送；需要等 TDLib / 等用户点审核的
//! 调用由 UI 线程暂存 Sender，等结果到了再回。
//!
//! 这样引擎里的工具实现可以写成同步函数（await 的语义等价）
//! 又不会让模型网络 / 工具循环阻塞 egui 帧。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::protocol::{ChatMessage, ChatUsage};

/// 引擎发起的宿主调用。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HostRequest {
    /// 发一条 TDLib 请求并等回包（request 里不用带 @extra，UI 侧会补）。
    Tdlib {
        request: serde_json::Value,
        /// 超时毫秒；0 = 默认 30s
        timeout_ms: u64,
    },
    /// 从 App 内存 / 当前界面取数据。
    Snapshot { kind: SnapshotKind, arg: i64 },
    /// 读某个会话的历史（引擎不直接碰磁盘）。
    LoadHistory {
        chat_id: i64,
        conversation_id: String,
    },
    /// 覆盖写历史（每轮之后 / 首次请求之前）。
    SaveHistory {
        chat_id: i64,
        conversation_id: String,
        messages: Vec<ChatMessage>,
    },
    /// 该聊天的当前会话；没有就新建（返回会话 id）。
    EnsureConversation { chat_id: i64, title: String },
    /// 记一次模型调用的用量。
    RecordUsage {
        chat_id: i64,
        conversation_id: String,
        usage: ChatUsage,
        context_length: Option<u64>,
    },
    /// 模型调 set_conversation_title：改会话标题。
    SetConversationTitle {
        chat_id: i64,
        conversation_id: String,
        title: String,
    },
    /// 写类工具的审核：UI 弹卡片，用户允许 / 拒绝后回包。
    Approval {
        title: String,
        reason: String,
        risk: String,
    },
    /// 把 read_image 转好的 JPEG 落盘到 <data>/ai_images/，返回绝对路径。
    SaveImage { bytes: Vec<u8> },
    /// 轻提示（toast）。
    Notify { level: String, text: String },
    /// 一轮中断现场（活动条）落盘，节流由 UI 侧决定。
    SaveTurn {
        chat_id: i64,
        conversation_id: String,
        entries: serde_json::Value,
        busy: bool,
        error: String,
    },
    /// 正常收尾 / 清空会话时删掉中断现场。
    ClearTurn { chat_id: i64 },
    /// 数据目录（read_image 等工具拼路径用）。
    DataDir,
    /// 取走本轮运行期间用户插入的消息（引擎在每个 step 结束时调用；返回 Vec<AiUserInsert>）。
    TakeUserInserts { chat_id: i64 },
}

/// 模型运行中用户插入的一条消息：当前 step 结束后作为 user 消息进入 history。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiUserInsert {
    pub text: String,
    pub images: Vec<String>,
    pub quote: Option<(i64, i64)>,
    pub command: Option<String>,
}

/// Snapshot 的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SnapshotKind {
    /// { user_id, name, username }
    SelfUser,
    /// arg=chat_id → 对话信息（标题 / 类型 / 话题模式 / 我的权限）
    ChatMeta,
    /// arg=user_id → { user_id, name, username, is_bot, is_deleted, is_support, is_premium }
    UserMeta,
    /// 当前会话已加载的消息窗口
    LoadedMessages,
    /// 当前屏幕上可见的消息 id（升序，相册只取首条）
    VisibleMessages,
    /// arg=message_id → 已加载消息的 brief，或 null
    LoadedMessage,
    /// arg=chat_id → 标题字符串
    ChatTitle,
    /// arg=user_id → 显示名
    UserName,
    /// 会话列表（接管候选 / 通知用）：[{chat_id,title,kind,user_id,is_bot,is_deleted,is_support}]
    AllChats,
    /// 是否示例数据构建（demo）
    IsMock,
}

/// 宿主调用的结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HostResult {
    Ok { value: serde_json::Value },
    Err { message: String },
    Approval { granted: bool, reason: String },
}

/// 引擎 → UI 的一次调用（reply 用于回送结果）。
#[derive(Debug)]
pub struct HostCall {
    pub id: u64,
    pub request: HostRequest,
    pub reply: Sender<HostResult>,
}

/// 宿主接口（引擎侧调用）。
pub trait AiHost: Send {
    fn call(&mut self, request: HostRequest) -> Result<serde_json::Value, String>;
    /// 弹审核卡片等用户决定；没有通道 / 被拒绝都返回 false。
    fn approval(&mut self, title: &str, reason: &str, risk: &str) -> Result<bool, String>;
}

/// 基于 mpsc 的宿主实现：把请求交给 UI 线程，阻塞等待结果（期间可被 cancel 打断）。
pub struct ChannelHost {
    pub tx: Sender<HostCall>,
    pub rx: Receiver<HostResult>,
    pub cancel: Arc<AtomicBool>,
    seq: u64,
}

impl ChannelHost {
    pub fn new(tx: Sender<HostCall>, rx: Receiver<HostResult>, cancel: Arc<AtomicBool>) -> Self {
        Self {
            tx,
            rx,
            cancel,
            seq: 0,
        }
    }
}

impl AiHost for ChannelHost {
    fn call(&mut self, request: HostRequest) -> Result<serde_json::Value, String> {
        self.seq += 1;
        let id = self.seq;
        let (reply, rx) = std::sync::mpsc::channel();
        self.tx
            .send(HostCall { id, request, reply })
            .map_err(|_| "AI 宿主通道已断开".to_string())?;
        // 单请求单回复：直接读 rx 会绕过 cancel 检查，这里用临时 host 复用 wait。
        let mut waiter = Waiter {
            rx,
            cancel: self.cancel.clone(),
        };
        match waiter.wait()? {
            HostResult::Ok { value } => Ok(value),
            HostResult::Err { message } => Err(message),
            HostResult::Approval { granted, reason } => {
                if granted {
                    Ok(serde_json::json!({ "granted": true }))
                } else {
                    Ok(serde_json::json!({ "granted": false, "reason": reason }))
                }
            }
        }
    }

    fn approval(&mut self, title: &str, reason: &str, risk: &str) -> Result<bool, String> {
        self.seq += 1;
        let id = self.seq;
        let (reply, rx) = std::sync::mpsc::channel();
        self.tx
            .send(HostCall {
                id,
                request: HostRequest::Approval {
                    title: title.to_string(),
                    reason: reason.to_string(),
                    risk: risk.to_string(),
                },
                reply,
            })
            .map_err(|_| "AI 宿主通道已断开".to_string())?;
        let mut waiter = Waiter {
            rx,
            cancel: self.cancel.clone(),
        };
        match waiter.wait()? {
            HostResult::Approval { granted, .. } => Ok(granted),
            HostResult::Ok { value } => Ok(value
                .get("granted")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)),
            HostResult::Err { message } => Err(message),
        }
    }
}

struct Waiter {
    rx: Receiver<HostResult>,
    cancel: Arc<AtomicBool>,
}

impl Waiter {
    fn wait(&mut self) -> Result<HostResult, String> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("用户已停止".to_string());
            }
            match self.rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(result) => return Ok(result),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("AI 宿主通道已断开".to_string())
                }
            }
        }
    }
}

/* ===================== 活动条条目 / 引擎事件 ===================== */

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiActivityEntry {
    pub id: String,
    /// user | thinking | output | tool
    pub kind: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// running | ok | error
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thought_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub enum EntryPatch {
    /// 整段覆盖（收尾时的最终文本）。
    Text(String),
    /// 流式增量：只追加 delta，避免每个分片都复制一次累积全文（H11）。
    TextDelta(String),
    Input(String),
    Output(String),
    Status(String),
    ThoughtMs(Option<u64>),
}

#[derive(Debug, Clone)]
pub enum AiEvent {
    EntryAdd(AiActivityEntry),
    EntryUpdate {
        id: String,
        patch: EntryPatch,
    },
    EntriesRemove(Vec<String>),
    ApprovalShow {
        title: String,
        reason: String,
    },
    ApprovalHide,
    Notify {
        level: String,
        text: String,
    },
    Finished {
        chat_id: i64,
        conversation_id: String,
        error: Option<String>,
        stopped: bool,
    },
}
