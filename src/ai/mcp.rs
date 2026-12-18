//! MCP 客户端：Streamable HTTP 与 stdio（JSON-RPC 2.0）。
//!
//! 只实现 AI 助手需要的子集：initialize → notifications/initialized →
//! tools/list（支持分页）→ tools/call。每个启用的服务器在发起一轮时建立连接，
//! 本轮工具循环内复用；回合结束后由 `Drop` 结束本地子进程。
//!
//! 这里不依赖 App / TDLib / UI；配置校验与转换也从设置里的行结构集中在这里，
//! 这样 UI 的保存前校验与运行时第二层校验用的是同一套规则（V1）。

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::settings::ai::AiMcpServer;

/// 客户端声明的 MCP 协议版本；服务器可以在 initialize 响应里回自己支持的版本。
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// 本地命令（stdio）只对桌面端生效；Android 只能走 URL。
pub fn stdio_supported() -> bool {
    !cfg!(target_os = "android")
}
/// 单个 JSON-RPC 请求的等待上限（工具调用可能较慢）。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// tools/list 最多翻几页。
const MAX_TOOL_PAGES: usize = 10;
/// OpenAI / Anthropic 的函数名长度上限（兼容处理）。
const MAX_EXPOSED_NAME: usize = 64;
/// 错误信息里最多保留多少字符。
const MAX_ERROR_CHARS: usize = 800;

/* ===================== 配置与工具类型 ===================== */

/// 服务器的连接方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpTransport {
    Stdio {
        command: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
        cwd: String,
    },
    Http {
        url: String,
        /// 已合并好的请求头（含 Bearer 令牌对应的 Authorization）。
        headers: Vec<(String, String)>,
    },
}

/// 运行时使用的 MCP 服务器配置（密钥值已经在内存里，不来自 settings.json）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerConfig {
    pub name: String,
    pub transport: McpTransport,
    /// true = 工具调用不再逐次弹审核卡片。
    pub auto_approve: bool,
}

/// 一个 MCP 服务器暴露的工具（名字是服务器给的原始名，不是命名空间后的名字）。
#[derive(Debug, Clone, PartialEq)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// 探测结果：连接并列出工具（设置页「测试连接」用）。
pub fn probe_server(config: &McpServerConfig) -> Result<Vec<McpTool>, String> {
    let session = McpSession::connect(config)?;
    Ok(session.tools)
}

/* ===================== 设置 → 运行时配置 ===================== */

/// 服务器名允许字符：字母、数字、-、_，1–32 个字符。
pub fn valid_server_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// 名字比较用的归一化：大小写、-、_ 都视为同一种写法（防止密钥键 / 工具名混淆）。
fn name_key(name: &str) -> String {
    name.trim().to_ascii_lowercase().replace('-', "_")
}

fn row_key_key(key: &str) -> String {
    key.trim().to_ascii_uppercase().replace('-', "_")
}

/// HTTP(S) URL 的轻量校验（不引 url crate）：scheme + 主机部分非空、无空白。
fn valid_http_url(url: &str) -> bool {
    let url = url.trim();
    let rest = if let Some(rest) = url.strip_prefix("http://") {
        rest
    } else if let Some(rest) = url.strip_prefix("https://") {
        rest
    } else {
        return false;
    };
    !rest.is_empty()
        && !rest.chars().any(|c| c.is_whitespace() || c.is_control())
        && !rest.starts_with('/')
}

/// RFC 7230 token（ureq 的 set() 遇到非法头名会 panic，必须在这里挡住）。
fn valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn valid_header_value(value: &str) -> bool {
    value
        .bytes()
        .all(|b| (b >= 0x20 && b != 0x7f) || b == b'\t')
}

fn valid_token(token: &str) -> bool {
    token.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// 保存前校验（设置页调用；运行时 `config_from_server` 会再校验一次）。
/// 返回逐条可读问题，空 = 合法。`taken` 是其它服务器的名字（不含自己）。
pub fn validate_server(server: &AiMcpServer, taken: &[String]) -> Vec<String> {
    validate_server_for_platform(server, taken, stdio_supported())
}

fn validate_server_for_platform(
    server: &AiMcpServer,
    taken: &[String],
    stdio_allowed: bool,
) -> Vec<String> {
    let mut problems: Vec<String> = Vec::new();
    let name = server.name.trim();
    if !valid_server_name(name) {
        problems.push("名称只能使用字母、数字、- 和 _，长度 1–32".to_string());
    } else if taken.iter().any(|other| name_key(other) == name_key(name)) {
        problems.push("已有同名 MCP 服务器".to_string());
    }
    let transport = if server.transport == "stdio" {
        "stdio"
    } else {
        "http"
    };
    if transport == "stdio" {
        if !stdio_allowed {
            problems.push("当前平台只支持 URL 连接".to_string());
        }
        if server.command.trim().is_empty() {
            problems.push("启动命令不能为空".to_string());
        }
        validate_rows(&server.env, true, "环境变量", &mut problems);
    } else {
        if !valid_http_url(&server.url) {
            problems.push("请输入 http:// 或 https:// 地址".to_string());
        }
        validate_rows(&server.headers, false, "请求头", &mut problems);
        if server.auth == "token" {
            if server.token.trim().is_empty() {
                problems.push("Bearer 令牌不能为空".to_string());
            } else if !valid_token(server.token.trim()) {
                problems.push("Bearer 令牌含非法字符".to_string());
            }
            if server
                .headers
                .iter()
                .any(|row| row.key.trim().eq_ignore_ascii_case("Authorization"))
            {
                problems.push("使用 Bearer 令牌时不要再单独添加 Authorization 请求头".to_string());
            }
        }
    }
    problems
}

fn validate_rows(
    rows: &[crate::settings::ai::AiMcpRow],
    is_env: bool,
    label: &str,
    problems: &mut Vec<String>,
) {
    let mut seen: Vec<String> = Vec::new();
    for row in rows {
        let key = row.key.trim();
        if key.is_empty() {
            problems.push(format!("{label}每一行都需要名称"));
            continue;
        }
        if is_env {
            if key.contains('=') || key.contains('\0') {
                problems.push(format!("环境变量名称 {key} 含非法字符"));
            }
        } else if !valid_header_name(key) {
            problems.push(format!("请求头名称 {key} 含非法字符"));
        } else if !valid_header_value(&row.value) {
            problems.push(format!("请求头 {key} 的值含控制字符"));
        }
        let normalized = if is_env {
            row_key_key(key)
        } else {
            key.to_ascii_lowercase()
        };
        if seen.iter().any(|existing| existing == &normalized) {
            problems.push(format!("{label}名称重复：{key}"));
        } else {
            seen.push(normalized);
        }
        if row.secret && row.value.trim().is_empty() {
            problems.push(format!("{label}「{key}」标记为密钥但值为空"));
        }
    }
}

/// 把设置行转换为运行时配置；非法配置返回第一个可读错误（供 UI / 引擎提示）。
pub fn config_from_server(server: &AiMcpServer) -> Result<McpServerConfig, String> {
    let problems = validate_server(server, &[]);
    if let Some(first) = problems.first() {
        return Err(first.clone());
    }
    let name = server.name.trim().to_string();
    let transport = if server.transport == "stdio" {
        let args: Vec<String> = server
            .args
            .iter()
            .map(|arg| arg.trim().to_string())
            .filter(|arg| !arg.is_empty())
            .collect();
        let env: Vec<(String, String)> = server
            .env
            .iter()
            .map(|row| (row.key.trim().to_string(), row.value.clone()))
            .collect();
        McpTransport::Stdio {
            command: server.command.trim().to_string(),
            args,
            env,
            cwd: server.cwd.trim().to_string(),
        }
    } else {
        let mut headers: Vec<(String, String)> = server
            .headers
            .iter()
            .map(|row| (row.key.trim().to_string(), row.value.clone()))
            .collect();
        if server.auth == "token" {
            headers.push((
                "Authorization".to_string(),
                format!("Bearer {}", server.token.trim()),
            ));
        }
        McpTransport::Http {
            url: server.url.trim().to_string(),
            headers,
        }
    };
    Ok(McpServerConfig {
        name,
        transport,
        auto_approve: server.auto_approve,
    })
}

/* ===================== 工具命名 ===================== */

fn sanitize_name_part(raw: &str) -> String {
    let out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        "tool".to_string()
    } else {
        out
    }
}

fn fnv1a32(text: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in text.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// 给 MCP 工具起模型可见的名字：`mcp__<server>__<tool>`。
/// 非安全字符替换为 `_`；超过 64 字符时截断并用哈希后缀保证唯一且可映射回来
/// （映射表在 `McpPool::entries`，不是靠名字反解）。
pub fn expose_tool_name(server: &str, tool: &str, used: &[String]) -> String {
    let mut base = format!(
        "mcp__{}__{}",
        sanitize_name_part(server),
        sanitize_name_part(tool)
    );
    if base.len() > MAX_EXPOSED_NAME {
        let hash = fnv1a32(&format!("{server}\0{tool}"));
        let suffix = format!("_{hash:08x}");
        let keep = MAX_EXPOSED_NAME.saturating_sub(suffix.len());
        base.truncate(keep);
        base.push_str(&suffix);
    }
    let mut name = base.clone();
    let mut suffix_no = 2usize;
    while used.iter().any(|existing| existing == &name) {
        let suffix = format!("_{suffix_no}");
        let keep = MAX_EXPOSED_NAME.saturating_sub(suffix.len());
        let mut candidate = base.chars().take(keep).collect::<String>();
        candidate.push_str(&suffix);
        name = candidate;
        suffix_no += 1;
    }
    name
}

/* ===================== JSON-RPC 传输 ===================== */

/// 传输层抽象：stdio 与 HTTP 都实现这一对方法；测试可替换成 Mock。
trait Rpc {
    fn request(&mut self, method: &str, params: Value) -> Result<Value, String>;
    fn notify(&mut self, method: &str, params: Value) -> Result<(), String>;
}

fn rpc_error_text(error: &Value) -> String {
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("未知错误");
    match error.get("code").and_then(Value::as_i64) {
        Some(code) => format!("MCP 错误 {code}：{message}"),
        None => format!("MCP 错误：{message}"),
    }
}

fn truncate_text(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

/* ===================== Stdio 传输 ===================== */

struct StdioTransport {
    server: String,
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: u64,
}

impl StdioTransport {
    fn spawn(
        server: &str,
        command: &str,
        args: &[String],
        env: &[(String, String)],
        cwd: &str,
    ) -> Result<Self, String> {
        let command = command.trim();
        if command.is_empty() {
            return Err("MCP 启动命令为空".to_string());
        }
        let mut process = platform_command(command, args);
        for (key, value) in env {
            process.env(key, value);
        }
        if !cwd.trim().is_empty() {
            process.current_dir(cwd.trim());
        }
        process
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = process
            .spawn()
            .map_err(|e| format!("启动 MCP 服务器 {server} 失败（{command}）：{e}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "无法获取 MCP 服务器标准输入".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法获取 MCP 服务器标准输出".to_string())?;
        if let Some(stderr) = child.stderr.take() {
            let server_name = server.to_string();
            let _ = std::thread::Builder::new()
                .name("mcp-stderr".to_string())
                .spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        if !line.trim().is_empty() {
                            eprintln!("[mcp:{server_name}] {line}");
                        }
                    }
                });
        }
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("mcp-stdout".to_string())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    match line {
                        Ok(line) => {
                            if tx.send(line).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            });
        Ok(Self {
            server: server.to_string(),
            child,
            stdin,
            lines: rx,
            next_id: 0,
        })
    }

    fn write_message(&mut self, message: &Value) -> Result<(), String> {
        let line =
            serde_json::to_string(message).map_err(|e| format!("MCP 消息序列化失败：{e}"))?;
        writeln!(self.stdin, "{line}")
            .map_err(|e| format!("写入 MCP 服务器 {} 失败：{e}", self.server))?;
        self.stdin
            .flush()
            .map_err(|e| format!("写入 MCP 服务器 {} 失败：{e}", self.server))
    }

    fn wait_response(&mut self, id: u64) -> Result<Value, String> {
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(format!("MCP 服务器 {} 响应超时", self.server));
            }
            let remaining = deadline.saturating_duration_since(now);
            match self.lines.recv_timeout(remaining) {
                Ok(line) => {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    let Ok(value) = serde_json::from_str::<Value>(line) else {
                        continue;
                    };
                    if value.get("id").and_then(Value::as_u64) != Some(id) {
                        continue;
                    }
                    if let Some(error) = value.get("error") {
                        return Err(rpc_error_text(error));
                    }
                    return Ok(value.get("result").cloned().unwrap_or(Value::Null));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err(format!("MCP 服务器 {} 响应超时", self.server));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let status = self
                        .child
                        .try_wait()
                        .ok()
                        .flatten()
                        .map(|status| format!("（{status}）"))
                        .unwrap_or_default();
                    return Err(format!("MCP 服务器 {} 已退出{status}", self.server));
                }
            }
        }
    }
}

impl Rpc for StdioTransport {
    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.write_message(&message)?;
        self.wait_response(id)
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let message = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.write_message(&message)
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
fn resolve_windows_program(program: &str) -> std::path::PathBuf {
    use std::path::Path;

    let program = program.trim();
    let direct = Path::new(program);
    if direct.is_file() {
        return direct.to_path_buf();
    }
    let has_extension = direct.extension().is_some();
    let has_separator = program.contains('/') || program.contains('\\');
    if has_separator && has_extension {
        return direct.to_path_buf();
    }
    if let Some(path_env) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_env) {
            if !has_extension {
                for ext in ["exe", "cmd", "bat", "com"] {
                    let candidate = dir.join(format!("{program}.{ext}"));
                    if candidate.is_file() {
                        return candidate;
                    }
                }
            }
            if !has_separator {
                let candidate = dir.join(program);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    direct.to_path_buf()
}

fn platform_command(program: &str, args: &[String]) -> Command {
    #[cfg(windows)]
    {
        // Windows 上 npx/python 等常是 .cmd / .bat 包装脚本，CreateProcess 不能直接执行；
        // 先用 PATH + PATHEXT 解析，脚本再交给 cmd /C（参数按独立 argv 传给 cmd）。
        let resolved = resolve_windows_program(program);
        let is_script = resolved
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
            .unwrap_or(false);
        if is_script {
            let mut command = Command::new("cmd");
            command.arg("/C").arg(&resolved).args(args);
            return command;
        }
        let mut command = Command::new(&resolved);
        command.args(args);
        command
    }
    #[cfg(not(windows))]
    {
        let mut command = Command::new(program);
        command.args(args);
        command
    }
}

/* ===================== Streamable HTTP 传输 ===================== */

struct HttpTransport {
    url: String,
    headers: Vec<(String, String)>,
    session_id: Option<String>,
    protocol_version: Option<String>,
    client: ureq::Agent,
    next_id: u64,
}

impl HttpTransport {
    fn new(url: &str, headers: &[(String, String)]) -> Result<Self, String> {
        let url = url.trim();
        if !valid_http_url(url) {
            return Err("MCP 服务器 URL 必须是 http:// 或 https:// 地址".to_string());
        }
        for (name, value) in headers {
            if !valid_header_name(name) {
                return Err(format!("请求头名称非法：{name}"));
            }
            if !valid_header_value(value) {
                return Err(format!("请求头 {name} 的值含控制字符"));
            }
        }
        let client = ureq::AgentBuilder::new()
            .user_agent(&crate::ai::user_agent())
            .timeout_connect(Duration::from_secs(15))
            .timeout(REQUEST_TIMEOUT)
            .build();
        Ok(Self {
            url: url.to_string(),
            headers: headers.to_vec(),
            session_id: None,
            protocol_version: None,
            client,
            next_id: 0,
        })
    }

    fn post(&mut self, body: &Value, expected_id: Option<u64>) -> Result<Value, String> {
        let payload =
            serde_json::to_string(body).map_err(|e| format!("MCP 请求序列化失败：{e}"))?;
        let mut request = self
            .client
            .post(&self.url)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json, text/event-stream");
        if let Some(version) = &self.protocol_version {
            request = request.set("MCP-Protocol-Version", version);
        }
        if let Some(session) = &self.session_id {
            request = request.set("Mcp-Session-Id", session);
        }
        for (name, value) in &self.headers {
            // 前面构造函数已校验；这里再判一次，避免以后有人绕过构造直接把外部值塞进 ureq（H12）。
            if valid_header_name(name) && valid_header_value(value) {
                request = request.set(name, value);
            }
        }
        let response = match request.send_string(&payload) {
            Ok(response) => response,
            Err(ureq::Error::Status(status, response)) => {
                let body = response.into_string().unwrap_or_default();
                let snippet = truncate_text(body.trim(), 300);
                return Err(if snippet.is_empty() {
                    format!("MCP 请求失败（HTTP {status}）")
                } else {
                    format!("MCP 请求失败（HTTP {status}）：{snippet}")
                });
            }
            Err(error) => return Err(format!("MCP 请求失败：{error}")),
        };
        if let Some(session) = response.header("Mcp-Session-Id") {
            let session = session.trim();
            if !session.is_empty() {
                self.session_id = Some(session.to_string());
            }
        }
        let content_type = response
            .header("Content-Type")
            .unwrap_or("")
            .to_ascii_lowercase();
        let text = response
            .into_string()
            .map_err(|e| format!("读取 MCP 响应失败：{e}"))?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        let trimmed = text.trim_start();
        let value = if content_type.contains("text/event-stream")
            || trimmed.starts_with("data:")
            || trimmed.starts_with("event:")
        {
            parse_sse_json(&text, expected_id)?
        } else {
            serde_json::from_str::<Value>(&text)
                .map_err(|e| format!("MCP 响应不是合法 JSON：{e}"))?
        };
        if self.protocol_version.is_none() {
            if let Some(version) = value
                .get("result")
                .and_then(|result| result.get("protocolVersion"))
                .and_then(Value::as_str)
            {
                self.protocol_version = Some(version.to_string());
            }
        }
        Ok(value)
    }
}

impl Rpc for HttpTransport {
    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let value = self.post(&body, Some(id))?;
        if let Some(error) = value.get("error") {
            return Err(rpc_error_text(error));
        }
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let body = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.post(&body, None)?;
        Ok(())
    }
}

/// 解析 Streamable HTTP 的 SSE 响应体，找与 `id` 匹配的 JSON-RPC 响应。
fn parse_sse_json(body: &str, id: Option<u64>) -> Result<Value, String> {
    let normalized = body.replace("\r\n", "\n").replace('\r', "\n");
    for block in normalized.split("\n\n") {
        let mut data_lines: Vec<&str> = Vec::new();
        for line in block.lines() {
            let line = line.trim_end();
            if let Some(rest) = line.strip_prefix("data:") {
                data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
            }
        }
        if data_lines.is_empty() {
            continue;
        }
        let data = data_lines.join("\n");
        let Ok(value) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        match id {
            None => return Ok(value),
            Some(expected) => {
                if value.get("id").and_then(Value::as_u64) == Some(expected) {
                    return Ok(value);
                }
            }
        }
    }
    match id {
        Some(expected) => Err(format!("MCP SSE 响应里没有 id={expected} 的结果")),
        None => Ok(Value::Null),
    }
}

/* ===================== 会话 ===================== */

struct McpSession {
    rpc: Box<dyn Rpc>,
    tools: Vec<McpTool>,
}

impl McpSession {
    fn connect(config: &McpServerConfig) -> Result<Self, String> {
        let rpc: Box<dyn Rpc> = match &config.transport {
            McpTransport::Stdio {
                command,
                args,
                env,
                cwd,
            } => Box::new(StdioTransport::spawn(
                &config.name,
                command,
                args,
                env,
                cwd,
            )?),
            McpTransport::Http { url, headers } => Box::new(HttpTransport::new(url, headers)?),
        };
        Self::with_rpc(rpc)
    }

    fn with_rpc(mut rpc: Box<dyn Rpc>) -> Result<Self, String> {
        let params = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "tdeeeg",
                "version": env!("CARGO_PKG_VERSION"),
            },
        });
        rpc.request("initialize", params)?;
        rpc.notify("notifications/initialized", json!({}))?;
        let tools = list_tools(rpc.as_mut())?;
        Ok(Self { rpc, tools })
    }

    fn call_tool(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        let result = self.rpc.request(
            "tools/call",
            json!({
                "name": name,
                "arguments": args,
            }),
        )?;
        if result.get("isError").and_then(Value::as_bool) == Some(true) {
            return Err(mcp_error_text(&result));
        }
        Ok(sanitize_tool_result(result))
    }
}

fn list_tools(rpc: &mut dyn Rpc) -> Result<Vec<McpTool>, String> {
    let mut tools: Vec<McpTool> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_TOOL_PAGES {
        let params = match &cursor {
            Some(cursor) => json!({ "cursor": cursor }),
            None => json!({}),
        };
        let result = rpc.request("tools/list", params)?;
        if let Some(items) = result.get("tools").and_then(Value::as_array) {
            for item in items {
                let Some(name) = item
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                else {
                    continue;
                };
                let description = item
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let input_schema = normalize_input_schema(item.get("inputSchema"));
                tools.push(McpTool {
                    name: name.to_string(),
                    description,
                    input_schema,
                });
            }
        }
        cursor = result
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|cursor| !cursor.is_empty())
            .map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    Ok(tools)
}

fn normalize_input_schema(schema: Option<&Value>) -> Value {
    match schema {
        Some(Value::Object(map)) => {
            let mut out = map.clone();
            if !out.contains_key("type") {
                out.insert("type".to_string(), json!("object"));
            }
            if out.get("type").and_then(Value::as_str) == Some("object")
                && !out.contains_key("properties")
            {
                out.insert("properties".to_string(), json!({}));
            }
            Value::Object(out)
        }
        _ => json!({ "type": "object", "properties": {} }),
    }
}

fn content_text(result: &Value) -> String {
    if let Some(items) = result.get("content").and_then(Value::as_array) {
        let parts: Vec<String> = items
            .iter()
            .filter_map(|item| {
                if item.get("type").and_then(Value::as_str) == Some("text") {
                    item.get("text").and_then(Value::as_str).map(str::to_string)
                } else {
                    None
                }
            })
            .filter(|text| !text.trim().is_empty())
            .collect();
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    serde_json::to_string(result).unwrap_or_default()
}

fn mcp_error_text(result: &Value) -> String {
    let text = truncate_text(content_text(result).trim(), MAX_ERROR_CHARS);
    if text.is_empty() {
        "MCP 工具返回错误".to_string()
    } else {
        text
    }
}

/// 压缩工具结果里的内嵌二进制（图片 / 音频 base64 等），避免把整段 base64 塞进模型上下文。
fn sanitize_tool_result(mut result: Value) -> Value {
    if let Some(content) = result.get_mut("content").and_then(Value::as_array_mut) {
        for item in content {
            let Some(object) = item.as_object_mut() else {
                continue;
            };
            let kind = object
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if kind == "image" || kind == "audio" {
                object.remove("data");
                object.insert("data_omitted".to_string(), Value::Bool(true));
            } else if kind == "resource" {
                if let Some(resource) = object.get_mut("resource").and_then(Value::as_object_mut) {
                    if resource.remove("blob").is_some() {
                        resource.insert("blob_omitted".to_string(), Value::Bool(true));
                    }
                }
            }
        }
    }
    result
}

/* ===================== 工具池 ===================== */

struct McpEntry {
    exposed: String,
    server: String,
    tool: McpTool,
    auto_approve: bool,
    session: usize,
}

/// 一轮内所有已连接 MCP 服务器的工具池。
pub struct McpPool {
    sessions: Vec<McpSession>,
    entries: Vec<McpEntry>,
    failures: Vec<(String, String)>,
}

impl Default for McpPool {
    fn default() -> Self {
        Self::empty()
    }
}

impl McpPool {
    pub fn empty() -> Self {
        Self {
            sessions: Vec::new(),
            entries: Vec::new(),
            failures: Vec::new(),
        }
    }

    /// 连接所有启用的服务器；单个失败只记录错误，不影响其它服务器与内置工具。
    pub fn connect_all(configs: &[McpServerConfig]) -> Self {
        let mut pool = Self::empty();
        let mut used: Vec<String> = Vec::new();
        for config in configs {
            match McpSession::connect(config) {
                Ok(session) => {
                    let session_index = pool.sessions.len();
                    let tools = session.tools.clone();
                    pool.sessions.push(session);
                    for tool in tools {
                        let exposed = expose_tool_name(&config.name, &tool.name, &used);
                        used.push(exposed.clone());
                        pool.entries.push(McpEntry {
                            exposed,
                            server: config.name.clone(),
                            tool,
                            auto_approve: config.auto_approve,
                            session: session_index,
                        });
                    }
                }
                Err(error) => {
                    eprintln!("[mcp] 连接 {} 失败：{}", config.name, error);
                    pool.failures.push((config.name.clone(), error));
                }
            }
        }
        pool
    }

    pub fn failures(&self) -> &[(String, String)] {
        &self.failures
    }

    pub fn has_tool(&self, exposed: &str) -> bool {
        self.entries.iter().any(|entry| entry.exposed == exposed)
    }

    pub fn auto_approve(&self, exposed: &str) -> bool {
        self.entries
            .iter()
            .find(|entry| entry.exposed == exposed)
            .map(|entry| entry.auto_approve)
            .unwrap_or(false)
    }

    /// 审核卡片上显示的人话来源：`服务器 / 原始工具名`。
    pub fn label(&self, exposed: &str) -> Option<String> {
        self.entries
            .iter()
            .find(|entry| entry.exposed == exposed)
            .map(|entry| format!("{} / {}", entry.server, entry.tool.name))
    }

    /// OpenAI 形状的工具定义（三协议共用，经 `prompt::tool_specs` 归一化）。
    pub fn tool_defs(&self) -> Vec<Value> {
        self.entries
            .iter()
            .map(|entry| {
                let description = if entry.tool.description.trim().is_empty() {
                    format!("MCP 服务器 {} 的工具 {}", entry.server, entry.tool.name)
                } else {
                    format!(
                        "MCP 服务器 {}：{}",
                        entry.server,
                        entry.tool.description.trim()
                    )
                };
                json!({
                    "type": "function",
                    "function": {
                        "name": entry.exposed,
                        "description": description,
                        "parameters": entry.tool.input_schema,
                    }
                })
            })
            .collect()
    }

    pub fn call(&mut self, exposed: &str, args: &Value) -> Result<Value, String> {
        let Some(entry) = self.entries.iter().find(|entry| entry.exposed == exposed) else {
            return Err(format!("未知 MCP 工具：{exposed}"));
        };
        let session_index = entry.session;
        let tool_name = entry.tool.name.clone();
        let server_name = entry.server.clone();
        let Some(session) = self.sessions.get_mut(session_index) else {
            return Err(format!("MCP 服务器 {server_name} 连接已失效"));
        };
        session.call_tool(&tool_name, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use crate::settings::ai::AiMcpRow;

    fn server(name: &str) -> AiMcpServer {
        AiMcpServer {
            name: name.to_string(),
            transport: "http".to_string(),
            url: "https://example.com/mcp".to_string(),
            auth: "none".to_string(),
            enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn exposed_names_are_sanitized_and_bounded() {
        let used: Vec<String> = Vec::new();
        let name = expose_tool_name("my server", "read file", &used);
        assert_eq!(name, "mcp__my_server__read_file");
        let long = expose_tool_name("server", &"very_long_tool_name_".repeat(5), &used);
        assert!(long.len() <= MAX_EXPOSED_NAME, "{long}");
        assert!(long.starts_with("mcp__server__"));
        let mut used2 = vec![name.clone()];
        let duplicate = expose_tool_name("my server", "read file", &used2);
        assert_ne!(duplicate, name);
        used2.push(duplicate.clone());
        let duplicate2 = expose_tool_name("my server", "read file", &used2);
        assert_ne!(duplicate2, duplicate);
        assert!(duplicate2.len() <= MAX_EXPOSED_NAME);
    }

    #[test]
    fn validates_server_fields() {
        let mut s = server("ok-name");
        assert!(
            validate_server(&s, &[]).is_empty(),
            "{:?}",
            validate_server(&s, &[])
        );

        s.name = "bad name".to_string();
        assert!(!validate_server(&s, &[]).is_empty());
        s.name = "ok-name".to_string();

        s.url = "ftp://example.com".to_string();
        assert!(!validate_server(&s, &[]).is_empty());
        s.url = "https://example.com/mcp".to_string();

        s.auth = "token".to_string();
        assert!(validate_server(&s, &[]).contains(&"Bearer 令牌不能为空".to_string()));
        s.token = "secret".to_string();
        assert!(validate_server(&s, &[]).is_empty());
        s.headers.push(AiMcpRow {
            key: "Authorization".to_string(),
            secret: false,
            value: "Bearer x".to_string(),
        });
        assert!(validate_server(&s, &[]).join(" ").contains("Authorization"));

        let duplicate = vec!["ok_name".to_string()];
        assert!(validate_server(&server("ok-name"), &duplicate)
            .join(" ")
            .contains("同名"));
    }

    #[test]
    fn android_rejects_local_command_servers() {
        let mut s = server("local");
        s.transport = "stdio".to_string();
        s.command = "node".to_string();
        assert!(validate_server(&s, &[]).is_empty(), "桌面端允许本地命令");
        let problems = validate_server_for_platform(&s, &[], false);
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("只支持 URL")),
            "{problems:?}"
        );
    }

    #[test]
    fn stdio_validation_and_conversion() {
        let mut s = server("local");
        s.transport = "stdio".to_string();
        assert!(!validate_server(&s, &[]).is_empty());
        s.command = " npx ".to_string();
        s.args = vec!["-y".to_string(), "".to_string(), "pkg".to_string()];
        s.env = vec![AiMcpRow {
            key: "TOKEN".to_string(),
            secret: true,
            value: "secret".to_string(),
        }];
        assert!(
            validate_server(&s, &[]).is_empty(),
            "{:?}",
            validate_server(&s, &[])
        );
        let cfg = config_from_server(&s).expect("valid config");
        assert_eq!(cfg.name, "local");
        match cfg.transport {
            McpTransport::Stdio {
                command, args, env, ..
            } => {
                assert_eq!(command, "npx");
                assert_eq!(args, vec!["-y".to_string(), "pkg".to_string()]);
                assert_eq!(env, vec![("TOKEN".to_string(), "secret".to_string())]);
            }
            _ => panic!("expected stdio"),
        }
    }

    #[test]
    fn parses_sse_response_by_id() {
        let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{}}\n\ndata: {\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"ok\":true}}\n\n";
        let value = parse_sse_json(body, Some(7)).expect("matching response");
        assert_eq!(value["result"]["ok"], true);
        assert!(parse_sse_json(body, Some(8)).is_err());
    }

    struct MockRpc {
        requests: Arc<Mutex<Vec<(String, Value)>>>,
        notified: Arc<Mutex<Vec<String>>>,
        call_is_error: bool,
    }

    impl Rpc for MockRpc {
        fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
            self.requests
                .lock()
                .map_err(|_| "锁失败".to_string())?
                .push((method.to_string(), params));
            match method {
                "initialize" => Ok(json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "serverInfo": { "name": "mock", "version": "1" }
                })),
                "tools/list" => Ok(json!({
                    "tools": [{
                        "name": "hello",
                        "description": "Say hello",
                        "inputSchema": { "type": "object", "properties": { "who": { "type": "string" } } }
                    }]
                })),
                "tools/call" if self.call_is_error => Ok(json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": "boom" }]
                })),
                "tools/call" => Ok(json!({
                    "content": [
                        { "type": "text", "text": "hi" },
                        { "type": "image", "mimeType": "image/png", "data": "QUJD" }
                    ]
                })),
                _ => Err(format!("unknown method {method}")),
            }
        }

        fn notify(&mut self, method: &str, _params: Value) -> Result<(), String> {
            self.notified
                .lock()
                .map_err(|_| "锁失败".to_string())?
                .push(method.to_string());
            Ok(())
        }
    }

    #[test]
    fn session_initializes_lists_tools_and_calls_them() {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let notified = Arc::new(Mutex::new(Vec::new()));
        let rpc = MockRpc {
            requests: requests.clone(),
            notified: notified.clone(),
            call_is_error: false,
        };
        let mut session = McpSession::with_rpc(Box::new(rpc)).expect("session");
        assert_eq!(session.tools.len(), 1);
        assert_eq!(session.tools[0].name, "hello");
        assert_eq!(
            *notified.lock().expect("notified"),
            vec!["notifications/initialized".to_string()]
        );
        let log = requests.lock().expect("requests");
        assert_eq!(log[0].0, "initialize");
        assert_eq!(log[0].1["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(log[1].0, "tools/list");
        drop(log);

        let result = session
            .call_tool("hello", &json!({"who": "me"}))
            .expect("call");
        let content = result["content"].as_array().expect("content");
        assert_eq!(content[0]["text"], "hi");
        assert_eq!(content[1]["data_omitted"], true);
        assert!(content[1].get("data").is_none());
    }

    #[test]
    fn session_surfaces_mcp_tool_error() {
        let rpc = MockRpc {
            requests: Arc::new(Mutex::new(Vec::new())),
            notified: Arc::new(Mutex::new(Vec::new())),
            call_is_error: true,
        };
        let mut session = McpSession::with_rpc(Box::new(rpc)).expect("session");
        let error = session
            .call_tool("hello", &json!({}))
            .expect_err("should error");
        assert_eq!(error, "boom");
    }

    #[test]
    fn http_transport_handles_session_header_and_sse() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut request = String::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = stream.read(&mut buf).expect("read");
                    if n == 0 {
                        break;
                    }
                    request.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(pos) = request.find("\r\n\r\n") {
                        let head = request[..pos].to_ascii_lowercase();
                        let length = head
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .and_then(|value| value.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if request.len() >= pos + 4 + length {
                            break;
                        }
                    }
                }
                let body_start = request.find("\r\n\r\n").map(|pos| pos + 4).unwrap_or(0);
                let body = &request[body_start..];
                let lower = request.to_ascii_lowercase();
                let (status, content_type, extra, response_body) = if body
                    .contains("\"initialize\"")
                {
                    (
                        "200 OK",
                        "application/json",
                        "Mcp-Session-Id: sess-1\r\n",
                        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"mock","version":"1"}}}"#,
                    )
                } else if body.contains("notifications/initialized") {
                    assert!(lower.contains("mcp-session-id: sess-1"), "{request}");
                    assert!(
                        lower.contains("mcp-protocol-version: 2025-06-18"),
                        "{request}"
                    );
                    ("202 Accepted", "application/json", "", "")
                } else {
                    assert!(body.contains("tools/list"), "{body}");
                    assert!(lower.contains("mcp-session-id: sess-1"), "{request}");
                    (
                        "200 OK",
                        "text/event-stream",
                        "",
                        "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"hello\",\"description\":\"hi\",\"inputSchema\":{\"type\":\"object\",\"properties\":{}}}]}}\n\n",
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                    response_body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        let config = McpServerConfig {
            name: "remote".to_string(),
            transport: McpTransport::Http {
                url: format!("http://{addr}/mcp"),
                headers: vec![("X-Test".to_string(), "1".to_string())],
            },
            auto_approve: false,
        };
        let session = McpSession::connect(&config).expect("connect");
        assert_eq!(session.tools.len(), 1);
        assert_eq!(session.tools[0].name, "hello");
        drop(session);
        handle.join().expect("server thread");
    }
}
