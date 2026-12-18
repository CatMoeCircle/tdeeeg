//! TDLib 脱敏诊断轨迹。
//!
//! 默认关闭。`TD_TDLIB_TRACE=off|metadata|redacted|full`：
//! - metadata：只记录类型、@extra、对象 id、错误码与耗时，不写 payload；
//! - redacted：写裁剪后的 payload，始终移除密钥/验证码/密码/消息正文；
//! - full：保留 payload，但消息正文仍需显式 `TD_TDLIB_TRACE_CONTENT=1`。
//!
//! 每个 TdLib client 持有独立 Trace，账户名从 `accounts/<id>/` 目录推导，
//! 因此多账户并发时不会互相覆盖。

use std::fs::{File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

const RING_LIMIT: usize = 512;
const SENSITIVE_KEYS: &[&str] = &[
    "api_hash",
    "database_encryption_key",
    "password",
    "verification_code",
    "authentication_code",
    "phone_number",
    "token",
    "access_token",
    "refresh_token",
    "secret",
    "private_key",
    "api_key",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Metadata,
    Redacted,
    Full,
}

impl Mode {
    fn from_env() -> Self {
        match std::env::var("TD_TDLIB_TRACE")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "metadata" => Self::Metadata,
            "redacted" => Self::Redacted,
            "full" => Self::Full,
            _ => Self::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Metadata => "metadata",
            Self::Redacted => "redacted",
            Self::Full => "full",
        }
    }
}

#[derive(Debug)]
struct Inner {
    mode: Mode,
    account: String,
    client_id: usize,
    session: String,
    file: Mutex<Option<File>>,
    ring: Mutex<Vec<Value>>,
}

#[derive(Debug, Clone)]
pub struct Trace {
    inner: Arc<Inner>,
}

impl Trace {
    pub fn new(data_dir: &Path, client_id: usize) -> Self {
        let mode = Mode::from_env();
        let account = account_id(data_dir);
        let session = format!(
            "{}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
            std::process::id()
        );
        let file = if mode == Mode::Off {
            None
        } else {
            let dir = data_dir.join("diagnostics");
            if let Err(error) = std::fs::create_dir_all(&dir) {
                eprintln!("[tdlib-trace] 创建诊断目录失败: {error}");
                None
            } else {
                let path = dir.join(format!("tdlib-{account}-{session}.jsonl"));
                match OpenOptions::new().create(true).append(true).open(path) {
                    Ok(file) => Some(file),
                    Err(error) => {
                        eprintln!("[tdlib-trace] 打开诊断文件失败: {error}");
                        None
                    }
                }
            }
        };
        Self {
            inner: Arc::new(Inner {
                mode,
                account,
                client_id,
                session,
                file: Mutex::new(file),
                ring: Mutex::new(Vec::new()),
            }),
        }
    }

    pub fn mode(&self) -> Mode {
        self.inner.mode
    }

    pub fn account(&self) -> &str {
        &self.inner.account
    }

    pub fn client_id(&self) -> usize {
        self.inner.client_id
    }

    pub fn request(&self, request: &Value) {
        self.record("request", request);
    }

    pub fn incoming(&self, value: &Value) {
        let extra = extra(value);
        let kind = if kind_name(value) == "error" {
            "error"
        } else if extra.is_empty() {
            "update"
        } else {
            "response"
        };
        self.record(kind, value);
    }

    pub fn event(&self, kind: &str, fields: Value) {
        self.record(kind, &fields);
    }

    fn record(&self, kind: &str, payload: &Value) {
        if self.inner.mode == Mode::Off {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let type_name = kind_name(payload);
        let extra = extra(payload);
        let mut record = json!({
            "ts_ms": now,
            "account": self.inner.account,
            "client_id": self.inner.client_id,
            "session": self.inner.session,
            "kind": kind,
            "@type": type_name,
            "@extra": extra,
        });
        copy_ids(payload, &mut record);
        if type_name == "error" {
            record["code"] = payload.get("code").cloned().unwrap_or(Value::Null);
            record["message"] = payload.get("message").cloned().unwrap_or(Value::Null);
        }
        if self.inner.mode != Mode::Metadata {
            let redacted = redact(payload, content_enabled());
            record["payload_hash"] = Value::String(payload_hash(&redacted));
            record["payload"] = redacted;
        } else {
            record["payload_hash"] = Value::String(payload_hash(payload));
        }
        if let Ok(mut ring) = self.inner.ring.lock() {
            if ring.len() >= RING_LIMIT {
                ring.remove(0);
            }
            ring.push(record.clone());
        }
        if let Ok(mut file) = self.inner.file.lock() {
            if let Some(file) = file.as_mut() {
                if let Ok(line) = serde_json::to_vec(&record) {
                    let _ = file.write_all(&line);
                    let _ = file.write_all(b"\n");
                    let _ = file.flush();
                }
            }
        }
    }

    pub fn snapshot(&self) -> Value {
        let ring = self
            .inner
            .ring
            .lock()
            .map(|ring| ring.clone())
            .unwrap_or_default();
        json!({
            "mode": self.inner.mode.label(),
            "account": self.inner.account,
            "client_id": self.inner.client_id,
            "session": self.inner.session,
            "records": ring,
        })
    }
}

fn account_id(data_dir: &Path) -> String {
    let parent_is_accounts = data_dir
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        == Some("accounts");
    if parent_is_accounts {
        data_dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("unknown")
            .to_owned()
    } else {
        "legacy".to_owned()
    }
}

fn kind_name(value: &Value) -> String {
    value
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or("event")
        .to_owned()
}

fn extra(value: &Value) -> String {
    value
        .get("@extra")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn copy_ids(payload: &Value, record: &mut Value) {
    for key in [
        "chat_id",
        "message_id",
        "file_id",
        "user_id",
        "supergroup_id",
        "basic_group_id",
    ] {
        if let Some(value) = payload.get(key) {
            record[key] = value.clone();
        }
    }
    if let Some(file) = payload.get("file") {
        for key in ["id", "message_id", "chat_id"] {
            if let Some(value) = file.get(key) {
                record[key] = value.clone();
            }
        }
    }
}

fn content_enabled() -> bool {
    std::env::var_os("TD_TDLIB_TRACE_CONTENT").is_some()
}

fn redact(value: &Value, include_content: bool) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, value) in map {
                let sensitive = SENSITIVE_KEYS.contains(&key.to_ascii_lowercase().as_str());
                let content = matches!(
                    key.to_ascii_lowercase().as_str(),
                    "text" | "content" | "caption" | "message_text" | "prompt" | "response"
                );
                if sensitive || (content && !include_content) {
                    out.insert(key.clone(), Value::String("[redacted]".to_owned()));
                } else {
                    out.insert(key.clone(), redact(value, include_content));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact(item, include_content))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn payload_hash(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn metadata_mode_never_writes_payload() {
        let trace = Trace {
            inner: Arc::new(Inner {
                mode: Mode::Metadata,
                account: "0".into(),
                client_id: 7,
                session: "test".into(),
                file: Mutex::new(None),
                ring: Mutex::new(Vec::new()),
            }),
        };
        trace.request(&json!({
            "@type": "sendMessage",
            "chat_id": 42,
            "content": {"@type": "inputMessageText", "text": "secret body"}
        }));
        let snapshot = trace.snapshot();
        assert_eq!(snapshot["records"][0]["chat_id"], 42);
        assert!(snapshot["records"][0].get("payload").is_none());
    }

    #[test]
    fn redaction_removes_secrets_and_default_message_body() {
        let value = json!({
            "@type": "checkAuthenticationPassword",
            "password": "p@ss",
            "content": {"@type": "inputMessageText", "text": "hello"},
            "chat_id": 9
        });
        let redacted = redact(&value, false);
        assert_eq!(redacted["password"], "[redacted]");
        assert_eq!(redacted["content"], "[redacted]");
        assert_eq!(redacted["chat_id"], 9);
    }

    #[test]
    fn full_content_still_redacts_credentials() {
        let value = json!({"api_hash": "abc", "text": "hello"});
        let redacted = redact(&value, true);
        assert_eq!(redacted["api_hash"], "[redacted]");
        assert_eq!(redacted["text"], "hello");
    }

    #[test]
    fn account_id_uses_numeric_account_directory() {
        assert_eq!(account_id(Path::new("run-data/accounts/12")), "12");
        assert_eq!(account_id(Path::new("run-data")), "legacy");
    }

    #[test]
    fn sensitive_key_set_has_no_duplicates() {
        let set: HashSet<_> = SENSITIVE_KEYS.iter().copied().collect();
        assert_eq!(set.len(), SENSITIVE_KEYS.len());
    }
}
