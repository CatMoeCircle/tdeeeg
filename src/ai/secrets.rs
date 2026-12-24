//! AI 敏感项本地存储（API Key / 搜索 Key / MCP 令牌）。
//!
//! 作用域：
//! - **AI 供应商 Key / 联网搜索 Key 跟随应用**：写 <数据目录>/ai/secrets.json，
//!   所有账户共用同一套供应商配置（token 供应商不随账号切换）；
//! - **MCP 服务器令牌 / 环境变量 / 请求头跟随账号**：写 <账户目录>/ai/secrets.json，
//!   因为 MCP 服务器清单本身属于账号级 AI 工具设置。
//!
//! settings.json 里的 AI Key 字段带 #[serde(skip)]（不随配置导出/泄露）。
//! 只保存用户自己输入的 key，不做任何演示注入；Unix 上限制 0600。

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

    /// 应用级 AI 密钥库（<数据目录>/ai/secrets.json）：供应商 Key / 搜索 Key。
    pub fn open_global(data_dir: &Path) -> Self {
        Self::open(&data_dir.join("ai"))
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

    /// 把按账户存放的供应商 Key / 搜索 Key 一次性并入全局密钥库。
    ///
    /// - 全局文件已存在时什么都不做（避免复活用户删过的 Key）；
    /// - 传入的目录按优先级排列（当前活动账户在第一位，同供应商以它为准）；
    /// - MCP 令牌仍留在各账户自己的 secrets.json，不复制到全局。
    pub fn migrate_legacy_global_secrets(data_dir: &Path, legacy_account_dirs: &[PathBuf]) -> bool {
        let dir = data_dir.join("ai");
        let path = dir.join("secrets.json");
        if path.exists() {
            return false;
        }
        let mut merged = AiSecrets::default();
        for account_dir in legacy_account_dirs {
            let legacy = Self::open(&account_dir.join("ai"));
            for (name, key) in legacy.data.providers {
                if !key.trim().is_empty() {
                    merged.providers.entry(name).or_insert(key);
                }
            }
            if merged.search_key.trim().is_empty() {
                merged.search_key = legacy.data.search_key;
            }
        }
        let mut store = Self { path, data: merged };
        store.data.version = 1;
        store.save();
        true
    }

    /// 用当前设置里的供应商 Key 全量替换：清空 Key 或删除供应商时同步移除旧条目，
    /// 避免旧 Key 在重启 / 新建同名供应商后复活。返回是否发生变化。
    pub fn replace_provider_keys(&mut self, keys: HashMap<String, String>) -> bool {
        if self.data.providers == keys {
            return false;
        }
        self.data.providers = keys;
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
