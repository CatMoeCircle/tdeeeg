//! AI 会话记录：对话元数据、当前会话、历史、中断现场与用量。
//!
//! 存为数据目录下的 JSON（atomic tmp+rename）：
//! - 一条会话一行：标题 / 时间 / 用量 / 历史（history 内联，覆盖写天然原子）；
//! - 每个聊天当前选中的会话单独记在 active；
//! - 用量由真正发请求的一方记账，接口没返回 usage 时本地估算也写进来。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::protocol::{ChatMessage, ChatUsage};

/// 单次 / 累计请求用量。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConversationUsage {
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub cache_write_tokens: u64,
    pub last_input_tokens: u64,
    pub last_output_tokens: u64,
    pub context_length: u64,
    pub last_at: u64,
}

impl ConversationUsage {
    pub fn absorb(
        &mut self,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        cached_tokens: Option<u64>,
        cache_write_tokens: Option<u64>,
        context_length: Option<u64>,
        at: u64,
    ) -> bool {
        let mut touched = false;
        if let Some(v) = input_tokens {
            self.input_tokens = self.input_tokens.saturating_add(v);
            self.last_input_tokens = v;
            touched = true;
        }
        if let Some(v) = output_tokens {
            self.output_tokens = self.output_tokens.saturating_add(v);
            self.last_output_tokens = v;
            touched = true;
        }
        if let Some(v) = cached_tokens {
            self.cached_tokens = self.cached_tokens.saturating_add(v);
            touched = true;
        }
        if let Some(v) = cache_write_tokens {
            self.cache_write_tokens = self.cache_write_tokens.saturating_add(v);
            touched = true;
        }
        if let Some(v) = context_length.filter(|v| *v > 0) {
            self.context_length = v;
            touched = true;
        }
        if touched {
            self.requests = self.requests.saturating_add(1);
            self.last_at = at;
        }
        touched
    }

    /// 从接口返回的 ChatUsage 记一次账（附加窗口长度）。
    pub fn absorb_usage(
        &mut self,
        usage: &ChatUsage,
        context_length: Option<u64>,
        at: u64,
    ) -> bool {
        self.absorb(
            usage.input_tokens,
            usage.output_tokens,
            usage.cached_tokens,
            usage.cache_write_tokens,
            context_length,
            at,
        )
    }

    pub fn context_percent(&self) -> f32 {
        if self.context_length == 0 {
            return 0.0;
        }
        (self.last_input_tokens as f32 / self.context_length as f32 * 100.0).clamp(0.0, 100.0)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiConversation {
    pub id: String,
    pub chat_id: i64,
    pub title: String,
    pub created_at: u64,
    pub updated_at: u64,
    /// 派生值：是否该聊天当前选中的会话（由 active 表决定，不落独立字段）
    #[serde(skip)]
    pub active: bool,
    pub usage: ConversationUsage,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<ChatMessage>,
}

/// 一轮 AI 的「中断现场」：活动条条目 + 所属会话 + 是否还在跑。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiTurnSnapshot {
    pub conversation_id: String,
    pub entries: serde_json::Value,
    pub busy: bool,
    pub error: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoreFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    conversations: Vec<AiConversation>,
    #[serde(default)]
    active: HashMap<String, String>,
    #[serde(default)]
    turn_states: HashMap<String, AiTurnSnapshot>,
}

/// 单个账号的 AI 会话存储（内存 + JSON 落盘）。
pub struct ConversationStore {
    path: PathBuf,
    data: StoreFile,
}

impl ConversationStore {
    /// 指定目录下的 conversations.json（目录一般 = <账户目录>/ai）。
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("conversations.json");
        let data = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<StoreFile>(&text).ok())
            .unwrap_or_default();
        let mut data = data;
        data.version = 1;
        Self { path, data }
    }

    /// 账号目录下的 ai/conversations.json；读不到 = 空库。
    pub fn load(account: &str) -> Self {
        Self::open(&store_path(account))
    }

    /// 空库（测试 / 无数据目录场景）。
    pub fn empty() -> Self {
        Self {
            path: PathBuf::new(),
            data: StoreFile::default(),
        }
    }

    fn save(&self) {
        let Some(dir) = self.path.parent() else {
            return;
        };
        if dir.as_os_str().is_empty() {
            return;
        }
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        let Ok(text) = serde_json::to_string(&self.data) else {
            return;
        };
        let tmp = self.path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }

    pub fn all(&self) -> &[AiConversation] {
        &self.data.conversations
    }

    pub fn list(&self, chat_id: i64) -> Vec<AiConversation> {
        let mut out: Vec<AiConversation> = self
            .data
            .conversations
            .iter()
            .filter(|c| c.chat_id == chat_id)
            .cloned()
            .collect();
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let picked = self
            .active_for(chat_id)
            .filter(|id| out.iter().any(|c| &c.id == id));
        for c in out.iter_mut() {
            c.active = picked.as_deref() == Some(c.id.as_str());
        }
        if !out.is_empty() && !out.iter().any(|c| c.active) {
            out[0].active = true;
        }
        out
    }

    pub fn list_all(&self) -> Vec<AiConversation> {
        let mut out: Vec<AiConversation> = self.data.conversations.clone();
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let mut marked: HashMap<i64, bool> = HashMap::new();
        for c in out.iter_mut() {
            c.active = self.data.active.get(&c.chat_id.to_string()) == Some(&c.id);
            if c.active {
                marked.insert(c.chat_id, true);
            }
        }
        for c in out.iter_mut() {
            if c.active || marked.contains_key(&c.chat_id) {
                continue;
            }
            c.active = true;
            marked.insert(c.chat_id, true);
        }
        out
    }

    fn active_for(&self, chat_id: i64) -> Option<String> {
        self.data.active.get(&chat_id.to_string()).cloned()
    }

    pub fn active_id(&self, chat_id: i64) -> Option<String> {
        self.active_for(chat_id)
    }

    pub fn find(&self, chat_id: i64, id: &str) -> Option<&AiConversation> {
        self.data
            .conversations
            .iter()
            .find(|c| c.chat_id == chat_id && c.id == id)
    }

    pub fn find_mut(&mut self, chat_id: i64, id: &str) -> Option<&mut AiConversation> {
        self.data
            .conversations
            .iter_mut()
            .find(|c| c.chat_id == chat_id && c.id == id)
    }

    pub fn create(&mut self, chat_id: i64, title: &str) -> AiConversation {
        let now = now_ms();
        let title = title.trim();
        let title = if title.is_empty() {
            tr_new_chat()
        } else {
            title.to_string()
        };
        let c = AiConversation {
            id: uuid(),
            chat_id,
            title,
            created_at: now,
            updated_at: now,
            active: true,
            usage: ConversationUsage::default(),
            history: Vec::new(),
        };
        self.data.conversations.push(c.clone());
        self.data.active.insert(chat_id.to_string(), c.id.clone());
        self.save();
        c
    }

    /// 选中某个会话；空 id = 该聊天的第一个。
    pub fn set_active(&mut self, chat_id: i64, id: &str) {
        let id = if id.trim().is_empty() {
            self.list(chat_id)
                .first()
                .map(|c| c.id.clone())
                .unwrap_or_default()
        } else {
            id.to_string()
        };
        if id.is_empty() {
            self.data.active.remove(&chat_id.to_string());
        } else {
            self.data.active.insert(chat_id.to_string(), id);
        }
        self.save();
    }

    /// 确保聊天有一个当前会话（没有就新建）。返回会话 id。
    pub fn ensure_active(&mut self, chat_id: i64, title: &str) -> String {
        if let Some(id) = self.active_for(chat_id) {
            if self.find(chat_id, &id).is_some() {
                return id;
            }
        }
        if let Some(first) = self.list(chat_id).first() {
            let id = first.id.clone();
            self.set_active(chat_id, &id);
            return id;
        }
        let c = self.create(chat_id, title);
        c.id
    }

    pub fn rename(
        &mut self,
        chat_id: i64,
        id: &str,
        title: &str,
    ) -> Result<AiConversation, String> {
        let now = now_ms();
        let Some(c) = self.find_mut(chat_id, id) else {
            return Err("对话不存在".to_string());
        };
        c.title = title.trim().to_string();
        c.updated_at = now;
        let out = c.clone();
        self.save();
        Ok(out)
    }

    pub fn delete(&mut self, chat_id: i64, id: &str) {
        self.data
            .conversations
            .retain(|c| !(c.chat_id == chat_id && c.id == id));
        if self.active_for(chat_id).as_deref() == Some(id) {
            let next = self.list(chat_id).first().map(|c| c.id.clone());
            match next {
                Some(next) => {
                    self.data.active.insert(chat_id.to_string(), next);
                }
                None => {
                    self.data.active.remove(&chat_id.to_string());
                }
            }
        }
        self.save();
    }

    pub fn clear_chat(&mut self, chat_id: i64) -> usize {
        let before = self.data.conversations.len();
        self.data.conversations.retain(|c| c.chat_id != chat_id);
        self.data.active.remove(&chat_id.to_string());
        self.data.turn_states.remove(&chat_id.to_string());
        self.save();
        before - self.data.conversations.len()
    }

    pub fn history(&self, chat_id: i64, id: &str) -> Vec<ChatMessage> {
        self.find(chat_id, id)
            .map(|c| c.history.clone())
            .unwrap_or_default()
    }

    pub fn save_history(
        &mut self,
        chat_id: i64,
        id: &str,
        messages: Vec<ChatMessage>,
    ) -> Result<(), String> {
        let Some(c) = self.find_mut(chat_id, id) else {
            return Err("对话不存在".to_string());
        };
        c.history = messages;
        self.save();
        Ok(())
    }

    pub fn record_usage(
        &mut self,
        chat_id: i64,
        id: &str,
        usage: &ChatUsage,
        context_length: Option<u64>,
    ) -> Option<ConversationUsage> {
        let now = now_ms();
        let c = self.find_mut(chat_id, id)?;
        c.usage.absorb_usage(usage, context_length, now);
        c.updated_at = now;
        let out = c.usage.clone();
        self.save();
        Some(out)
    }

    pub fn turn(&self, chat_id: i64) -> Option<AiTurnSnapshot> {
        self.data.turn_states.get(&chat_id.to_string()).cloned()
    }

    pub fn save_turn(&mut self, chat_id: i64, snapshot: AiTurnSnapshot) {
        self.data.turn_states.insert(chat_id.to_string(), snapshot);
        self.save();
    }

    pub fn clear_turn(&mut self, chat_id: i64) {
        self.data.turn_states.remove(&chat_id.to_string());
        self.save();
    }
}

fn store_path(account: &str) -> PathBuf {
    let account = sanitise_account(account);
    crate::tdlib::default_data_dir().join("ai").join(account)
}

fn sanitise_account(account: &str) -> String {
    let s = account.trim();
    if s.is_empty() {
        return "default".to_string();
    }
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 极简 uuid v4（会话 id，不需要密码学强度）。
pub fn uuid() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut seed = nanos as u64 ^ (std::process::id() as u64) << 32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    let hex = |v: u64, n: usize| {
        format!(
            "{:0width$x}",
            v & ((1u128 << (n * 4)) - 1) as u64,
            width = n
        )
    };
    format!(
        "{}-{}-4{}-a{}-{}",
        hex(next(), 8),
        hex(next(), 4),
        hex(next(), 3),
        hex(next(), 3),
        hex(next(), 12)
    )
}

fn tr_new_chat() -> String {
    crate::i18n::tr_own("新对话")
}

/// CJK 按 1 字符 1 token、其余按 4 字符 1 token 估算（向上取整）。
pub fn estimate_tokens(chars_cjk: u64, chars_other: u64) -> u64 {
    chars_cjk + chars_other.div_ceil(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_absorbs_and_keeps_last() {
        let mut u = ConversationUsage::default();
        assert!(u.absorb(Some(1000), Some(200), Some(800), None, Some(128_000), 1));
        assert!(u.absorb(Some(1500), Some(300), None, Some(0), None, 2));
        assert_eq!(u.requests, 2);
        assert_eq!(u.input_tokens, 2500);
        assert_eq!(u.last_input_tokens, 1500);
        assert_eq!(u.context_percent(), 1500.0 / 128000.0 * 100.0);
        assert!(!ConversationUsage::default().absorb(None, None, None, None, None, 3));
    }

    #[test]
    fn store_crud_and_active() {
        let mut s = ConversationStore::empty();
        let a = s.create(7, "甲");
        let b = s.create(7, "乙");
        assert_eq!(s.list(7).len(), 2);
        assert!(s.list(7).iter().find(|c| c.id == b.id).unwrap().active);
        s.set_active(7, &a.id);
        assert!(s.list(7).iter().find(|c| c.id == a.id).unwrap().active);
        s.save_history(
            7,
            &a.id,
            vec![ChatMessage {
                role: "user".into(),
                text: "hi".into(),
                ..Default::default()
            }],
        )
        .expect("save history");
        assert_eq!(s.history(7, &a.id).len(), 1);
        s.delete(7, &a.id);
        assert_eq!(s.list(7).len(), 1);
        assert!(s.list(7)[0].active);
    }

    #[test]
    fn uuid_shape_is_unique() {
        let a = uuid();
        let b = uuid();
        assert_ne!(a, b);
        assert_eq!(a.split('-').count(), 5);
    }

    #[test]
    fn account_name_is_sanitised() {
        assert_eq!(sanitise_account("  "), "default");
        assert_eq!(sanitise_account("a/b c"), "a_b_c");
    }
}
