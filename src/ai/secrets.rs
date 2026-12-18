//! AI 敏感项本地存储（API Key / 搜索 Key）。
//!
//! settings.json 里的 AI Key 字段带 #[serde(skip)]（不随配置导出/泄露）；但 AI 每次
//! 启动都要用，所以单独落一份 <账户目录>/ai/secrets.json，Unix 上限制 0600。
//! 只保存用户自己输入的 key，不做任何演示注入。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSecrets {
    pub version: u32,
    pub providers: HashMap<String, String>,
    pub search_key: String,
    /// 自定义 MCP 服务器的令牌 / 环境变量 / 请求头值（也包含非密钥行，统一不写 settings.json）
    pub mcp: HashMap<String, McpSecrets>,
}

/// 一个 MCP 服务器保存在 secrets.json 里的值。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpSecrets {
    pub token: String,
    pub env: HashMap<String, String>,
    pub headers: HashMap<String, String>,
}

pub struct SecretsStore {
    path: PathBuf,
    data: AiSecrets,
}

impl SecretsStore {
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("secrets.json");
        let mut data: AiSecrets = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        data.version = 1;
        Self { path, data }
    }

    pub fn empty() -> Self {
        Self {
            path: PathBuf::new(),
            data: AiSecrets::default(),
        }
    }

    pub fn provider_key(&self, provider: &str) -> Option<&str> {
        self.data
            .providers
            .get(provider)
            .map(String::as_str)
            .filter(|key| !key.trim().is_empty())
    }

    pub fn search_key(&self) -> Option<&str> {
        if self.data.search_key.trim().is_empty() {
            None
        } else {
            Some(self.data.search_key.as_str())
        }
    }

    pub fn set_provider_key(&mut self, provider: &str, key: &str) -> bool {
        let key = key.trim();
        if key.is_empty() {
            return self.data.providers.remove(provider).is_some();
        }
        if self.data.providers.get(provider).map(String::as_str) == Some(key) {
            return false;
        }
        self.data
            .providers
            .insert(provider.to_string(), key.to_string());
        true
    }

    pub fn set_search_key(&mut self, key: &str) -> bool {
        let key = key.trim();
        if self.data.search_key == key {
            return false;
        }
        self.data.search_key = key.to_string();
        true
    }

    pub fn mcp(&self, server: &str) -> Option<&McpSecrets> {
        self.data.mcp.get(server)
    }

    /// 用当前设置里的全部 MCP 值整体替换（删除服务器 / 行时同步清理旧值）。
    pub fn replace_mcp(&mut self, mcp: HashMap<String, McpSecrets>) {
        self.data.mcp = mcp;
    }

    pub fn save(&self) {
        let Some(dir) = self.path.parent() else {
            return;
        };
        if dir.as_os_str().is_empty() {
            return;
        }
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        let Ok(text) = serde_json::to_string_pretty(&self.data) else {
            return;
        };
        let tmp = self.path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_err() {
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        let _ = std::fs::rename(&tmp, &self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_and_skip_empty() {
        let mut store = SecretsStore::empty();
        assert!(store.set_provider_key("DeepSeek", "sk-x"));
        assert!(!store.set_provider_key("DeepSeek", "sk-x"));
        assert_eq!(store.provider_key("DeepSeek"), Some("sk-x"));
        assert!(store.set_search_key("search-x"));
        assert_eq!(store.search_key(), Some("search-x"));
        assert!(store.set_provider_key("DeepSeek", ""));
        assert_eq!(store.provider_key("DeepSeek"), None);
    }

    #[test]
    fn mcp_values_round_trip() {
        let mut store = SecretsStore::empty();
        let mut env = HashMap::new();
        env.insert("TOKEN".to_string(), "secret".to_string());
        let mut headers = HashMap::new();
        headers.insert("X-Api-Key".to_string(), "k".to_string());
        let mut map = HashMap::new();
        map.insert(
            "local".to_string(),
            McpSecrets {
                token: "t".to_string(),
                env,
                headers,
            },
        );
        store.replace_mcp(map);
        let found = store.mcp("local").expect("mcp secrets");
        assert_eq!(found.token, "t");
        assert_eq!(found.env.get("TOKEN").map(String::as_str), Some("secret"));
        assert_eq!(
            found.headers.get("X-Api-Key").map(String::as_str),
            Some("k")
        );
        store.replace_mcp(HashMap::new());
        assert!(store.mcp("local").is_none());
    }
}
