//! 三协议对话客户端（同步版，ureq 流式）。
//!
//! Responses / Chat Completions / Anthropic Messages
//! 三套请求体与流式解析，用阻塞 ureq + 取消标志（egui 单线程
//! 没有 async runtime，模型请求在后台线程跑，事件经 mpsc 交回 UI 线程）。
//!
//! 事件形状（text-delta / reasoning-delta / tool-input-start / tool-input-delta）
//! 字段 delta / id / toolName。

#[path = "anthropic.rs"]
pub mod anthropic;
#[path = "openai.rs"]
pub mod openai;
#[path = "prompt.rs"]
pub mod prompt;
#[path = "sse.rs"]
pub mod sse;

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use sse::Event;

/* ===== 线上消息 / 回复 ===== */

/// 一条消息：既是发给模型的内容，也是落盘历史。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatMessage {
    /// system | user | assistant | tool
    pub role: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ChatToolCall>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tool_call_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tool_name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thought_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_meta: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatToolCall {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub arguments: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_executed: Option<bool>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatReply {
    pub text: String,
    pub reasoning: String,
    pub tool_calls: Vec<ChatToolCall>,
    pub usage: ChatUsage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_meta: Option<serde_json::Value>,
}

/* ===== 流式事件 ===== */

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ChatStreamEvent {
    TextStart {
        id: String,
    },
    TextDelta {
        id: String,
        delta: String,
    },
    TextEnd {
        id: String,
    },
    ReasoningStart {
        id: String,
    },
    ReasoningDelta {
        id: String,
        delta: String,
    },
    ReasoningEnd {
        id: String,
    },
    ToolInputStart {
        id: String,
        #[serde(rename = "toolName")]
        tool_name: String,
    },
    ToolInputDelta {
        id: String,
        delta: String,
    },
    Finish {
        usage: ChatUsage,
    },
}

pub type Emit<'a> = &'a mut dyn FnMut(ChatStreamEvent) -> Result<(), String>;

/* ===== 协议 / 客户端 ===== */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// OpenAI Responses（POST {base}/responses）
    Responses,
    /// OpenAI Chat Completions（POST {base}/chat/completions，默认）
    Chat,
    /// Anthropic Messages（POST {base}/messages）
    Anthropic,
}

impl Format {
    pub fn of(format: &str) -> Self {
        match format {
            "openai-responses" => Self::Responses,
            "anthropic" => Self::Anthropic,
            _ => Self::Chat,
        }
    }

    /// 设置页里的 format 数字（0 Chat / 1 Responses / 2 Anthropic）。
    pub fn of_index(index: usize) -> Self {
        match index {
            1 => Self::Responses,
            2 => Self::Anthropic,
            _ => Self::Chat,
        }
    }
}

/// 供应商 `/models` 返回的一条可添加模型。
///
/// 只保留设置页需要的字段：模型 ID、可选展示名，以及供应商返回的上下文 /
/// 最大输出元数据（拿不到时为 0）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteModel {
    pub id: String,
    /// 展示名；空串或与 ID 相同表示只有 ID
    pub name: String,
    pub context_length: u32,
    pub max_output: u32,
}

/// 供应商用来识别客户端的「APP 来源字段」。
///
/// 需求：自定义请求头里只要没有改动这一项，默认值就必须一直带着——默认头先写、
/// 自定义同名头再覆盖，见 `ChatClient::request_headers`。
pub const APP_SOURCE_HEADER: &str = "User-Agent";

/// 一次对话请求的全部输入。
pub struct ChatClient<'a> {
    pub format: Format,
    /// base_url，含版本路径（如 https://api.deepseek.com/v1）
    pub endpoint: &'a str,
    pub api_key: &'a str,
    pub model: &'a str,
    /// 工具的 OpenAI 形状定义
    pub tools: &'a [serde_json::Value],
    /// 思考档位的 API 参数值（空 / none / off = 不发思考参数）
    pub effort: Option<&'a str>,
    pub max_output_tokens: Option<u32>,
    /// 是否挂供应商侧的托管 web_search
    pub hosted_web_search: bool,
    /// 供应商自定义请求头（已由 [parse_custom_headers] 解析校验）。
    ///
    /// 同名（不区分大小写）覆盖默认头，没覆盖到的默认头照常发送。
    pub headers: &'a [(String, String)],
}

impl<'a> ChatClient<'a> {
    pub fn effort_on(&self) -> Option<&'a str> {
        self.effort.map(str::trim).filter(|e| {
            !e.is_empty() && !e.eq_ignore_ascii_case("none") && !e.eq_ignore_ascii_case("off")
        })
    }

    /// 默认请求头（含认证头与 APP 来源字段）。
    fn default_headers(&self) -> Vec<(&'static str, String)> {
        let mut headers = vec![
            ("Content-Type", "application/json".to_string()),
            ("Accept", "text/event-stream".to_string()),
            (APP_SOURCE_HEADER, crate::ai::user_agent()),
        ];
        match self.format {
            Format::Anthropic => {
                headers.push(("x-api-key", self.api_key.to_string()));
                headers.push(("anthropic-version", "2023-06-01".to_string()));
            }
            _ => headers.push(("Authorization", format!("Bearer {}", self.api_key))),
        }
        headers
    }

    /// 最终请求头：默认头在前，自定义头同名（不区分大小写）覆盖、其余追加。
    ///
    /// 顺序固定为「先默认后覆盖」，所以用户没写 APP 来源字段时它一定在请求里。
    fn request_headers(&self) -> Vec<(String, String)> {
        let out: Vec<(String, String)> = self
            .default_headers()
            .into_iter()
            .map(|(name, value)| (name.to_string(), value))
            .collect();
        apply_custom_headers(out, self.headers)
    }

    fn post(&self, path: &str, body: &serde_json::Value) -> Result<ureq::Response, String> {
        let url = format!("{}{}", self.endpoint.trim_end_matches('/'), path);
        let agent = http_client()?;
        let mut req = agent.post(&url);
        for (name, value) in self.request_headers() {
            // 名字 / 值都已在 parse_custom_headers 校验过，默认头是常量；ureq 的
            // set() 遇到非法头会 panic，所以这里不允许把外部数据原样塞进来（H12）。
            req = req.set(&name, &value);
        }
        let payload = serde_json::to_string(body).map_err(|e| format!("AI 请求序列化失败: {e}"))?;
        match req.send_string(&payload) {
            Ok(resp) => Ok(resp),
            Err(ureq::Error::Status(status, resp)) => {
                let body = resp.into_string().unwrap_or_default();
                let snippet: String = body.chars().take(400).collect();
                Err(format!("AI 对话失败 (HTTP {status}): {snippet}"))
            }
            Err(e) => Err(format!("AI 对话失败: {e}")),
        }
    }

    /// 一次性请求（流式不可用时的兜底）
    pub fn generate(&self, messages: &[ChatMessage]) -> Result<ChatReply, String> {
        let (path, body) = match self.format {
            Format::Responses => ("/responses", openai::responses_body(self, messages, false)?),
            Format::Chat => (
                "/chat/completions",
                openai::chat_body(self, messages, false)?,
            ),
            Format::Anthropic => ("/messages", anthropic::body(self, messages, false)?),
        };
        let resp = self.post(path, &body)?;
        let text = resp
            .into_string()
            .map_err(|e| format!("AI 对话失败: 读取响应失败: {e}"))?;
        let v: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| format!("AI 对话失败: 响应不是合法 JSON: {e}"))?;
        match self.format {
            Format::Responses => openai::parse_responses_reply(&v),
            Format::Chat => openai::parse_chat_reply(&v),
            Format::Anthropic => anthropic::parse_reply(&v),
        }
    }

    /// 流式请求：边解析边把事件推给调用方，返回拼好的完整回复。
    ///
    /// cancel 为真时直接丢掉连接、返回空回复（这一轮不会写进历史）。
    pub fn stream(
        &self,
        messages: &[ChatMessage],
        cancel: &AtomicBool,
        emit: Emit<'_>,
    ) -> Result<ChatReply, String> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(ChatReply::default());
        }
        let (path, body) = match self.format {
            Format::Responses => ("/responses", openai::responses_body(self, messages, true)?),
            Format::Chat => (
                "/chat/completions",
                openai::chat_body(self, messages, true)?,
            ),
            Format::Anthropic => ("/messages", anthropic::body(self, messages, true)?),
        };
        let resp = self.post(path, &body)?;
        let mut reader = resp.into_reader();
        let mut parser = sse::Parser::default();
        let mut state = StreamState::new(self.format);
        let mut buf = [0u8; 8192];
        let mut silent_rounds = 0u32;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(ChatReply::default());
            }
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    silent_rounds = 0;
                    for ev in parser.push(&buf[..n]) {
                        state.on_event(&ev, emit)?;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    // 读超时只是「这段时间没有新块」：继续等，同时有机会响应停止。
                    silent_rounds += 1;
                    if silent_rounds > 480 {
                        return Err("AI 对话失败: 长时间没有收到数据".to_string());
                    }
                    continue;
                }
                Err(e) => return Err(format!("AI 对话失败: {e}")),
            }
        }
        for ev in parser.finish() {
            state.on_event(&ev, emit)?;
        }
        let reply = state.finish();
        if !reply.text.is_empty() {
            let _ = emit(ChatStreamEvent::TextEnd { id: "text".into() });
        }
        if !reply.reasoning.is_empty() {
            let _ = emit(ChatStreamEvent::ReasoningEnd {
                id: "reasoning".into(),
            });
        }
        let _ = emit(ChatStreamEvent::Finish {
            usage: reply.usage.clone(),
        });
        Ok(reply)
    }
}

/// 流式状态机：三协议各自的累积器
pub enum StreamState {
    Responses(openai::ResponsesStream),
    Chat(openai::ChatStream),
    Anthropic(anthropic::Stream),
}

impl StreamState {
    pub fn new(format: Format) -> Self {
        match format {
            Format::Responses => Self::Responses(openai::ResponsesStream::default()),
            Format::Chat => Self::Chat(openai::ChatStream::default()),
            Format::Anthropic => Self::Anthropic(anthropic::Stream::default()),
        }
    }

    pub fn on_event(&mut self, ev: &Event, emit: Emit<'_>) -> Result<(), String> {
        match self {
            Self::Responses(s) => s.on_event(ev, emit),
            Self::Chat(s) => s.on_event(ev, emit),
            Self::Anthropic(s) => s.on_event(ev, emit),
        }
    }

    pub fn finish(self) -> ChatReply {
        match self {
            Self::Responses(s) => s.finish(),
            Self::Chat(s) => s.finish(),
            Self::Anthropic(s) => s.finish(),
        }
    }
}

/// 对话用的 HTTP 客户端：不设总超时，只限连接与单次读间隔（5s 读超时用于检查停止）。
fn http_client() -> Result<&'static ureq::Agent, String> {
    static CLIENT: OnceLock<Result<ureq::Agent, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            let ua = crate::ai::user_agent();
            Ok(ureq::AgentBuilder::new()
                .user_agent(&ua)
                .timeout_connect(Duration::from_secs(20))
                .timeout_read(Duration::from_secs(5))
                .build())
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// 模型列表用的 HTTP 客户端：非流式 GET，给足连接与总时长上限。
fn model_list_client() -> Result<&'static ureq::Agent, String> {
    static CLIENT: OnceLock<Result<ureq::Agent, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            let agent = ureq::AgentBuilder::new()
                .user_agent(&crate::ai::user_agent())
                .timeout_connect(Duration::from_secs(15))
                .timeout(Duration::from_secs(30))
                .build();
            Ok(agent)
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// 把自定义头合并进默认头：同名（不区分大小写）覆盖，其余追加。
fn apply_custom_headers(
    mut out: Vec<(String, String)>,
    custom: &[(String, String)],
) -> Vec<(String, String)> {
    for (name, value) in custom {
        match out
            .iter()
            .position(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            Some(index) => out[index].1 = value.clone(),
            None => out.push((name.clone(), value.clone())),
        }
    }
    out
}

/// 模型列表请求头：默认带 APP 来源字段与认证头，再叠加供应商自定义头。
fn model_list_headers(
    format: Format,
    api_key: &str,
    custom: &[(String, String)],
) -> Vec<(String, String)> {
    let mut defaults: Vec<(String, String)> = vec![
        ("Accept".to_string(), "application/json".to_string()),
        (APP_SOURCE_HEADER.to_string(), crate::ai::user_agent()),
    ];
    if !api_key.trim().is_empty() {
        match format {
            Format::Anthropic => {
                defaults.push(("x-api-key".to_string(), api_key.to_string()));
                defaults.push(("anthropic-version".to_string(), "2023-06-01".to_string()));
            }
            _ => defaults.push(("Authorization".to_string(), format!("Bearer {api_key}"))),
        }
    }
    apply_custom_headers(defaults, custom)
}

/// 连接测试：GET `{endpoint}/models`，返回可用于「搜索模型」添加的模型列表。
///
/// 这不是对话请求，不会消耗模型 tokens；只验证地址 / Key / 请求头是否可用，
/// 并把供应商返回的模型列表交给设置页。`custom` 是已校验的自定义请求头。
pub fn fetch_models(
    format: Format,
    endpoint: &str,
    api_key: &str,
    custom: &[(String, String)],
) -> Result<Vec<RemoteModel>, String> {
    let base = endpoint.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("接口地址为空".to_string());
    }
    if api_key.bytes().any(|b| !(0x20..=0x7e).contains(&b)) {
        return Err("API Key 含非法字符".to_string());
    }
    let url = if base.ends_with("/models") {
        base.to_string()
    } else {
        format!("{base}/models")
    };
    let agent = model_list_client()?;
    let mut req = agent.get(&url);
    for (name, value) in model_list_headers(format, api_key, custom) {
        // 默认头是常量，自定义头在 parse_custom_headers 校验过，api_key 也在上面
        // 检查过可打印 ASCII；ureq 的 set() 遇到非法头会 panic（H12）。
        req = req.set(&name, &value);
    }
    let resp = match req.call() {
        Ok(resp) => resp,
        Err(ureq::Error::Status(status, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            let snippet: String = body.trim().chars().take(300).collect();
            return Err(if snippet.is_empty() {
                format!("HTTP {status}")
            } else {
                format!("HTTP {status}: {snippet}")
            });
        }
        Err(e) => return Err(format!("请求失败: {e}")),
    };
    let text = resp
        .into_string()
        .map_err(|e| format!("读取响应失败: {e}"))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("响应不是合法 JSON: {e}"))?;
    parse_models_response(&value)
}

/// 解析供应商 `/models` 响应。兼容 OpenAI `data[]`、Anthropic `data[]`、
/// 以及部分网关的 `models[]` / `result.models[]` / 顶层数组。
///
/// 展示名与上下文 / 输出字段各家命名不同，按常见字段宽松读取；缺失就留空。
pub fn parse_models_response(value: &serde_json::Value) -> Result<Vec<RemoteModel>, String> {
    let entries = if let Some(arr) = value.as_array() {
        arr
    } else if let Some(arr) = value.get("data").and_then(serde_json::Value::as_array) {
        arr
    } else if let Some(arr) = value.get("models").and_then(serde_json::Value::as_array) {
        arr
    } else if let Some(arr) = value
        .get("result")
        .and_then(|result| result.get("models").or_else(|| result.get("data")))
        .and_then(serde_json::Value::as_array)
    {
        arr
    } else {
        return Err("响应里没有模型列表".to_string());
    };
    let mut out: Vec<RemoteModel> = Vec::new();
    for item in entries {
        let Some(id) = extract_model_id(item) else {
            continue;
        };
        let raw_name = first_string(item, &["display_name", "displayName", "name", "title"]);
        let name = raw_name.filter(|name| name != &id).unwrap_or_default();
        let model = RemoteModel {
            id,
            name,
            context_length: extract_context_length(item),
            max_output: extract_max_output(item),
        };
        if !out.iter().any(|existing| existing.id == model.id) {
            out.push(model);
        }
    }
    out.sort_by(|a, b| {
        a.id.to_ascii_lowercase()
            .cmp(&b.id.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

fn extract_model_id(item: &serde_json::Value) -> Option<String> {
    match item {
        serde_json::Value::String(id) => {
            let id = id.trim();
            (!id.is_empty()).then(|| id.to_string())
        }
        serde_json::Value::Object(_) => {
            first_string(item, &["id", "model", "name"]).filter(|id| !id.is_empty())
        }
        _ => None,
    }
}

fn first_string(item: &serde_json::Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        item.get(*key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    })
}

fn number_to_u32(value: &serde_json::Value) -> Option<u32> {
    let number = value
        .as_u64()
        .or_else(|| {
            value
                .as_f64()
                .filter(|n| n.is_finite() && *n > 0.0)
                .map(|n| n as u64)
        })
        .or_else(|| {
            value
                .as_str()
                .and_then(|text| text.trim().parse::<u64>().ok())
        })?;
    Some(u32::try_from(number).unwrap_or(u32::MAX))
}

fn first_number(item: &serde_json::Value, keys: &[&str]) -> Option<u32> {
    keys.iter().find_map(|key| {
        item.get(*key)
            .and_then(number_to_u32)
            .filter(|number| *number > 0)
    })
}

fn nested_number(item: &serde_json::Value, containers: &[&str], keys: &[&str]) -> Option<u32> {
    containers.iter().find_map(|container| {
        item.get(*container)
            .and_then(|nested| first_number(nested, keys))
    })
}

fn extract_context_length(item: &serde_json::Value) -> u32 {
    first_number(
        item,
        &[
            "context_length",
            "contextLength",
            "context_window",
            "contextWindow",
            "max_context_length",
            "max_input_tokens",
            "input_token_limit",
        ],
    )
    .or_else(|| {
        nested_number(
            item,
            &[
                "top_provider",
                "topProvider",
                "limit",
                "limits",
                "token_limits",
                "capabilities",
            ],
            &[
                "context_length",
                "context_window",
                "context",
                "max_input_tokens",
            ],
        )
    })
    .unwrap_or(0)
}

fn extract_max_output(item: &serde_json::Value) -> u32 {
    first_number(
        item,
        &[
            "max_output_tokens",
            "maxOutputTokens",
            "max_output",
            "maxOutput",
            "max_completion_tokens",
            "maxCompletionTokens",
            "output_token_limit",
            "max_tokens",
        ],
    )
    .or_else(|| {
        nested_number(
            item,
            &[
                "top_provider",
                "topProvider",
                "limit",
                "limits",
                "token_limits",
                "capabilities",
            ],
            &[
                "max_completion_tokens",
                "max_output_tokens",
                "max_output",
                "output",
                "max_tokens",
            ],
        )
    })
    .unwrap_or(0)
}

/// 事件里的字符串字段（缺省 = 空串）
pub(crate) fn s_field<'v>(v: &'v serde_json::Value, key: &str) -> &'v str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

/// 事件里的 u64 字段（有的供应商发字符串）
pub(crate) fn u_field(v: &serde_json::Value, key: &str) -> Option<u64> {
    v.get(key).and_then(|x| {
        x.as_u64()
            .or_else(|| x.as_str().and_then(|s| s.parse().ok()))
    })
}

/// 解析供应商的「自定义请求头」文本：每行一条 `Key: Value`。
///
/// - 空行与 `#` 开头的行跳过（允许写注释）；
/// - 名字按 RFC 7230 token 校验，值不允许控制字符（防 CRLF 头注入，也避免 ureq
///   `set()` 对非法头 panic）；
/// - 同名（不区分大小写）后者覆盖前者。
///
/// 错误带 1 起算的行号，UI / toast 直接显示（V3：非法输入必须有可见反馈）。
pub fn parse_custom_headers(raw: &str) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (index, line) in raw.lines().enumerate() {
        let line_no = index + 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(format!("第 {line_no} 行缺少冒号，格式为 Key: Value"));
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() {
            return Err(format!("第 {line_no} 行缺少请求头名称"));
        }
        let token_ok = name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
        if !token_ok {
            return Err(format!("第 {line_no} 行请求头名称含非法字符：{name}"));
        }
        if value.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f) {
            return Err(format!("第 {line_no} 行请求头值含控制字符"));
        }
        match out
            .iter()
            .position(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            Some(index) => out[index].1 = value.to_string(),
            None => out.push((name.to_string(), value.to_string())),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(headers: &[(String, String)]) -> ChatClient<'_> {
        ChatClient {
            format: Format::Chat,
            endpoint: "https://example.com/v1",
            api_key: "k",
            model: "m",
            tools: &[],
            effort: None,
            max_output_tokens: None,
            hosted_web_search: false,
            headers,
        }
    }

    /// 默认头必须带 APP 来源字段（自定义头为空时也在）。
    #[test]
    fn default_headers_carry_the_app_source_header() {
        let c = client(&[]);
        let headers = c.request_headers();
        let ua = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(APP_SOURCE_HEADER))
            .map(|(_, value)| value.as_str());
        assert_eq!(ua, Some(crate::ai::user_agent().as_str()));
        assert!(headers.iter().any(|(name, _)| name == "Authorization"));
    }

    /// 自定义同名头覆盖默认头（大小写不敏感），其它默认头不受影响。
    #[test]
    fn custom_header_overrides_only_the_same_default_header() {
        let custom = vec![
            ("user-AGENT".to_string(), "my-client/9".to_string()),
            ("X-Custom".to_string(), "1".to_string()),
        ];
        let c = client(&custom);
        let headers = c.request_headers();
        let ua: Vec<&str> = headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("User-Agent"))
            .map(|(_, value)| value.as_str())
            .collect();
        assert_eq!(ua.len(), 1, "同名默认头只能留下一条");
        assert_eq!(ua[0], "my-client/9");
        assert!(headers
            .iter()
            .any(|(name, value)| name == "Authorization" && value == "Bearer k"));
        assert!(headers
            .iter()
            .any(|(name, value)| name == "X-Custom" && value == "1"));
    }

    /// 非法 header 名 / 值必须被拒绝，并且错误里带行号（UI 要能提示）。
    #[test]
    fn invalid_custom_headers_are_rejected_with_line_number() {
        assert_eq!(
            parse_custom_headers("# 注释\nX-Ok: 1").map(|items| items.len()),
            Ok(1)
        );
        let no_colon = parse_custom_headers("X-Bad").err().unwrap_or_default();
        assert!(no_colon.contains("第 1 行"), "{no_colon}");
        let bad_name = parse_custom_headers("X Bad: 1").err().unwrap_or_default();
        assert!(bad_name.contains("第 1 行"), "{bad_name}");
        let bad_value = parse_custom_headers("X-Test: a\u{1}b")
            .err()
            .unwrap_or_default();
        assert!(bad_value.contains("第 1 行"), "{bad_value}");
        let second_line = parse_custom_headers("X-Ok: 1\nX-Bad")
            .err()
            .unwrap_or_default();
        assert!(second_line.contains("第 2 行"), "{second_line}");
    }

    /// OpenAI / MiMo 这类只返回 id 的 `/models`：模型 ID 进下拉，展示名留空。
    #[test]
    fn parses_plain_openai_model_list() {
        let value = serde_json::json!({
            "object": "list",
            "data": [
                { "id": "mimo-v2.6-pro", "object": "model" },
                { "id": "mimo-v2.5-asr", "object": "model" },
                { "id": "mimo-v2.6-flash", "object": "model" }
            ]
        });
        let models = parse_models_response(&value).expect("应解析成功");
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["mimo-v2.5-asr", "mimo-v2.6-flash", "mimo-v2.6-pro"]
        );
        assert!(models.iter().all(|m| m.name.is_empty()));
        assert!(models
            .iter()
            .all(|m| m.context_length == 0 && m.max_output == 0));
    }

    /// 带展示名 / 上下文 / 输出元数据的响应（Anthropic、OpenRouter、models.dev 等形状）。
    #[test]
    fn parses_model_metadata_from_common_shapes() {
        let value = serde_json::json!({
            "data": [
                {
                    "id": "deepseek-v4-pro",
                    "display_name": "DeepSeek-V4-Pro",
                    "context_window": 1000000,
                    "max_output_tokens": 393000
                },
                {
                    "id": "deepseek-flash",
                    "displayName": "DeepSeek-V4.1-Flash",
                    "context_length": 1000000,
                    "top_provider": { "max_completion_tokens": 393216 }
                },
                {
                    "id": "gateway-model",
                    "name": "Gateway Model",
                    "limit": { "context": 200000, "output": 64000 }
                }
            ]
        });
        let models = parse_models_response(&value).expect("应解析成功");
        let flash = models
            .iter()
            .find(|m| m.id == "deepseek-flash")
            .expect("缺 deepseek-flash");
        assert_eq!(flash.name, "DeepSeek-V4.1-Flash");
        assert_eq!(flash.context_length, 1_000_000);
        assert_eq!(flash.max_output, 393_216);

        let pro = models
            .iter()
            .find(|m| m.id == "deepseek-v4-pro")
            .expect("缺 deepseek-v4-pro");
        assert_eq!(pro.name, "DeepSeek-V4-Pro");
        assert_eq!(pro.context_length, 1_000_000);
        assert_eq!(pro.max_output, 393_000);

        let gateway = models
            .iter()
            .find(|m| m.id == "gateway-model")
            .expect("缺 gateway-model");
        assert_eq!(gateway.name, "Gateway Model");
        assert_eq!(gateway.context_length, 200_000);
        assert_eq!(gateway.max_output, 64_000);
    }

    /// 混合格式：数组 / models[] / result.models[] 都可读；重复 ID 去重，无名项跳过。
    #[test]
    fn parses_alternate_model_list_shapes_and_deduplicates() {
        let top = serde_json::json!(["m-2", { "id": "m-1" }, "m-2", { "id": "" }]);
        let models = parse_models_response(&top).expect("顶层数组");
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["m-1", "m-2"]
        );

        let wrapped = serde_json::json!({
            "result": {
                "models": [
                    { "model": "z-model", "title": "Z" },
                    { "id": "z-model", "title": "重复" }
                ]
            }
        });
        let models = parse_models_response(&wrapped).expect("result.models");
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "z-model");
        assert_eq!(models[0].name, "Z");

        assert!(parse_models_response(&serde_json::json!({ "error": "bad" })).is_err());
    }

    /// 连接测试必须 GET `{endpoint}/models`，不是 POST /chat/completions；
    /// 默认认证头 + APP 来源字段照常发送，自定义头同名覆盖。
    #[test]
    fn fetch_models_calls_models_endpoint_with_auth_and_custom_headers() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地端口");
        let addr = listener.local_addr().expect("本地地址");
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("接受请求");
            let mut buf = [0u8; 4096];
            let mut request = String::new();
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                request.push_str(&String::from_utf8_lossy(&buf[..n]));
                if request.contains("\r\n\r\n") {
                    break;
                }
            }
            let body = r#"{"object":"list","data":[{"id":"mimo-v2.6-flash"}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
            request
        });
        let custom = vec![
            ("Authorization".to_string(), "Bearer override".to_string()),
            ("X-Extra".to_string(), "1".to_string()),
        ];
        let models = fetch_models(
            Format::Chat,
            &format!("http://{addr}/v1/"),
            "sk-test",
            &custom,
        )
        .expect("获取模型列表应成功");
        let request = handle.join().expect("测试服务线程");
        assert!(
            request.starts_with("GET /v1/models HTTP/1.1\r\n"),
            "{request}"
        );
        let lower = request.to_ascii_lowercase();
        assert!(
            lower.contains("authorization: bearer override\r\n"),
            "{request}"
        );
        assert!(
            !lower.contains("authorization: bearer sk-test"),
            "{request}"
        );
        assert!(lower.contains("x-extra: 1\r\n"), "{request}");
        assert!(lower.contains("user-agent: tdeeeg/"), "{request}");
        assert_eq!(
            models,
            vec![RemoteModel {
                id: "mimo-v2.6-flash".to_string(),
                ..Default::default()
            }]
        );
    }

    /// HTTP 失败必须把状态码与服务端错误片段带回界面（V3），不能假成功。
    #[test]
    fn fetch_models_reports_http_error() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地端口");
        let addr = listener.local_addr().expect("本地地址");
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("接受请求");
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let body = r#"{"error":"invalid api key"}"#;
            let response = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        });
        let err = fetch_models(Format::Anthropic, &format!("http://{addr}/v1"), "sk", &[])
            .expect_err("401 必须返回错误");
        handle.join().expect("测试服务线程");
        assert!(err.contains("HTTP 401"), "{err}");
        assert!(err.contains("invalid api key"), "{err}");
    }
}
