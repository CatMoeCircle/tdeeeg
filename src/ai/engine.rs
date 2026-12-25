//! AI agent 循环（后台线程）。
//!
//! 组装 system prompt -> 流式调用模型 ->
//! 工具调用经审核 / 执行 -> 结果回填 -> 再调，直到模型不再要工具或用户停止。
//! 工具执行通过 AiHost 同步请求 UI 线程（见 crate::ai::host 的模块注释）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;

use super::host::{
    AiActivityEntry, AiEvent, AiHost, AiUserInsert, EntryPatch, HostRequest, SnapshotKind,
};
use super::protocol::{
    ChatClient, ChatMessage, ChatReply, ChatStreamEvent, ChatToolCall, ChatUsage, Format,
};
use super::{prompts, tools};

/// 流式断流重试上限（只在已经收到内容后）。
pub const MAX_STREAM_RETRIES: usize = 5;

#[derive(Debug, Clone, Default)]
pub struct ThreadRef {
    pub id: i64,
    pub chat_id: i64,
    /// forum | dm | comment
    pub kind: String,
}

#[derive(Debug, Clone, Default)]
pub struct TurnPermissions {
    pub delete_messages: bool,
    pub restrict_members: bool,
    pub can_post: bool,
}

/// 发起一轮所需的全部 owned 参数（不能借 self.settings 进后台线程）。
#[derive(Debug, Clone, Default)]
pub struct TurnConfig {
    pub account: String,
    pub chat_id: i64,
    pub conversation_id: String,
    pub conversation_title: String,
    pub text: String,
    pub images: Vec<String>,
    pub quote: Option<(i64, i64)>,
    pub command: Option<String>,
    pub thread: Option<ThreadRef>,
    pub perms: Option<TurnPermissions>,
    pub endpoint: String,
    pub format: usize,
    pub api_key: String,
    /// 供应商自定义请求头原始文本（每行 `Key: Value`，解析见 `ai::protocol`）。
    pub headers: String,
    pub model: String,
    pub effort: Option<String>,
    pub max_output: Option<u32>,
    pub context_length: u64,
    pub sees_images: bool,
    /// 下发给模型的工具名
    pub tools: Vec<String>,
    /// compress_context 的摘要要求（用户自定义优先，空 / 全空白回落到内置默认）
    pub compress_context_prompt: String,
    /// 启用的 MCP 服务器（每轮开始时连接并列出工具）
    pub mcp_servers: Vec<super::mcp::McpServerConfig>,
    /// 启用的技能 Markdown（系统提示列摘要，load_skill 按需读全文）
    pub skills: Vec<super::skills::SkillConfig>,
    pub hosted_web_search: bool,
    pub client_search: bool,
    pub search_endpoint: String,
    pub search_model: String,
    pub search_key: Option<String>,
    pub approval_policy: String,
    pub skip_approval: Vec<String>,
}

/// 起一轮：返回事件接收端与线程句柄。
pub fn spawn_turn(
    cfg: TurnConfig,
    host_call_tx: Sender<super::host::HostCall>,
    host_result_rx: Receiver<super::host::HostResult>,
    cancel: Arc<AtomicBool>,
) -> (Receiver<AiEvent>, std::thread::JoinHandle<()>) {
    let (events_tx, events_rx) = std::sync::mpsc::channel();
    let join = std::thread::Builder::new()
        .name("ai-turn".to_string())
        .spawn(move || {
            let mut host =
                super::host::ChannelHost::new(host_call_tx, host_result_rx, cancel.clone());
            let mut emit = |event: AiEvent| {
                let _ = events_tx.send(event);
            };
            let outcome = run_turn(&cfg, &mut host, &mut emit, &cancel);
            let _ = emit(AiEvent::Finished {
                chat_id: cfg.chat_id,
                conversation_id: cfg.conversation_id.clone(),
                error: outcome.err(),
                stopped: cancel.load(Ordering::Relaxed),
            });
        })
        // 线程起不来时退化为一个立即结束的句柄：调用方 join 不会挂起，本轮按失败收尾（H12 / V3）。
        .unwrap_or_else(|error| {
            eprintln!("[ai] 无法启动 AI 线程: {error}");
            std::thread::spawn(|| {})
        });
    (events_rx, join)
}

fn run_turn(
    cfg: &TurnConfig,
    host: &mut dyn AiHost,
    emit: &mut dyn FnMut(AiEvent),
    cancel: &AtomicBool,
) -> Result<(), String> {
    let mut history: Vec<ChatMessage> = host
        .call(HostRequest::LoadHistory {
            chat_id: cfg.chat_id,
            conversation_id: cfg.conversation_id.clone(),
        })
        .ok()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    let mut first = history.is_empty();
    history.push(ChatMessage {
        role: "user".into(),
        text: cfg.text.clone(),
        attachments: cfg.images.clone(),
        ..Default::default()
    });
    emit(AiEvent::EntryAdd(AiActivityEntry {
        id: next_id("user"),
        kind: "user".into(),
        text: cfg.text.clone(),
        status: "ok".into(),
        ..Default::default()
    }));
    trim_history(&mut history);
    save(host, cfg, &history);

    let mut mcp = super::mcp::McpPool::connect_all(&cfg.mcp_servers);
    let failures = mcp.failures().to_vec();
    for (server, error) in failures {
        eprintln!("[mcp] 服务器 {server} 连接失败：{error}");
        emit(AiEvent::Notify {
            level: "warning".into(),
            text: format!("MCP 服务器 {server} 连接失败：{error}"),
        });
    }
    let names: Vec<&str> = cfg.tools.iter().map(String::as_str).collect();
    let mut schema = tools::tools_schema(&names);
    schema.extend(mcp.tool_defs());
    // load_skill 被用户关掉时，系统提示不再列技能（否则模型会去调用一个没下发的工具）。
    let skill_summaries: Vec<prompts::SkillSummary> =
        if cfg.tools.iter().any(|name| name == "load_skill") {
            cfg.skills
                .iter()
                .map(|skill| prompts::SkillSummary {
                    name: &skill.name,
                    description: &skill.description,
                })
                .collect()
        } else {
            Vec::new()
        };
    let mut title = cfg.conversation_title.clone();
    let mut tool_ctx = ToolCtx {
        chat_id: cfg.chat_id,
        conversation_id: cfg.conversation_id.clone(),
        thread: cfg.thread.clone(),
        pending_images: Vec::new(),
    };

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let system = prompts::system_prompt(&prompts::SystemPromptInput {
            chat_id: cfg.chat_id,
            title: &title,
            first,
            search: web_search_available(cfg),
            skills: &skill_summaries,
            quote: cfg.quote,
            command: cfg.command.as_deref(),
            thread: cfg.thread.as_ref().map(|t| prompts::ThreadInfo {
                id: t.id,
                chat_id: t.chat_id,
                kind: &t.kind,
            }),
            perms: cfg.perms.as_ref().map(|p| prompts::TurnPermissions {
                delete_messages: p.delete_messages,
                restrict_members: p.restrict_members,
                can_post: p.can_post,
            }),
            compress: cfg.tools.iter().any(|name| name == "compress_context"),
            compress_prompt: &cfg.compress_context_prompt,
        });
        first = false;
        let mut messages = Vec::with_capacity(history.len() + 1);
        messages.push(ChatMessage {
            role: "system".into(),
            text: system,
            ..Default::default()
        });
        messages.extend(history.iter().cloned());

        let called = call_model(cfg, &messages, &schema, emit, cancel)?;
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        record_usage(cfg, host, &messages, &called);

        let client_calls: Vec<ChatToolCall> = called
            .tool_calls
            .iter()
            .filter(|call| call.provider_executed != Some(true))
            .cloned()
            .collect();
        history.push(ChatMessage {
            role: "assistant".into(),
            text: called.text.clone(),
            reasoning: called.reasoning.clone(),
            tool_calls: client_calls.clone(),
            thought_ms: called.thought_ms,
            provider_meta: called.reasoning_meta.clone(),
            ..Default::default()
        });
        if client_calls.is_empty() {
            let inserted = append_user_inserts(host, cfg, &mut history, emit);
            trim_history(&mut history);
            save(host, cfg, &history);
            if !inserted {
                return Ok(());
            }
            continue;
        }

        for call in client_calls {
            let outcome = if cancel.load(Ordering::Relaxed) {
                tools::ToolReply::Error {
                    code: "internal",
                    message: "用户已停止，未执行".to_string(),
                    issues: Vec::new(),
                }
            } else {
                dispatch_tool(
                    cfg,
                    host,
                    &mut tool_ctx,
                    &mut mcp,
                    &call,
                    emit,
                    &mut history,
                )
            };
            let content = tools::reply_text(&call.name, &outcome);
            let is_error = tools::is_error(&outcome);
            emit(AiEvent::EntryUpdate {
                id: tool_entry_id(&call.id),
                patch: EntryPatch::Status(if is_error {
                    "error".into()
                } else {
                    "ok".into()
                }),
            });
            emit(AiEvent::EntryUpdate {
                id: tool_entry_id(&call.id),
                patch: EntryPatch::Output(content.clone()),
            });
            history.push(ChatMessage {
                role: "tool".into(),
                tool_call_id: call.id.clone(),
                tool_name: call.name.clone(),
                text: content,
                ..Default::default()
            });
        }
        let images = tool_ctx.pending_images.split_off(0);
        if !images.is_empty() && !cancel.load(Ordering::Relaxed) {
            history.push(ChatMessage {
                role: "user".into(),
                text: String::new(),
                attachments: images,
                ..Default::default()
            });
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        // 这一步（模型回复 + 工具执行）结束了：把运行期间用户插的话追加进 history，
        // 紧接着的下一轮模型调用会看到它。
        append_user_inserts(host, cfg, &mut history, emit);
        trim_history(&mut history);
        save(host, cfg, &history);
        title = host
            .call(HostRequest::Snapshot {
                kind: SnapshotKind::ChatTitle,
                arg: cfg.chat_id,
            })
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| title.clone());
    }

    trim_history(&mut history);
    save(host, cfg, &history);
    Ok(())
}

fn web_search_available(cfg: &TurnConfig) -> bool {
    if !cfg.tools.iter().any(|name| name == "web_search") {
        return false;
    }
    cfg.client_search || cfg.hosted_web_search
}

fn save(host: &mut dyn AiHost, cfg: &TurnConfig, history: &[ChatMessage]) {
    let _ = host.call(HostRequest::SaveHistory {
        chat_id: cfg.chat_id,
        conversation_id: cfg.conversation_id.clone(),
        messages: history.to_vec(),
    });
}

/// 取走运行期间用户插的话（UI 线程队列）并追加成 user 消息。
/// 返回是否真的插入了消息；没有插话 = false（本轮可以按原逻辑结束）。
fn append_user_inserts(
    host: &mut dyn AiHost,
    cfg: &TurnConfig,
    history: &mut Vec<ChatMessage>,
    emit: &mut dyn FnMut(AiEvent),
) -> bool {
    let value = host
        .call(HostRequest::TakeUserInserts {
            chat_id: cfg.chat_id,
        })
        .unwrap_or(Value::Null);
    let inserts: Vec<AiUserInsert> = serde_json::from_value(value).unwrap_or_default();
    if inserts.is_empty() {
        return false;
    }
    for insert in inserts {
        let mut text = insert.text.clone();
        if let Some(command) = insert.command.as_deref() {
            if let Some(hint) = prompts::command_prompt(command) {
                text.push_str("\n\n");
                text.push_str(hint);
            }
        }
        if let Some((quote_chat_id, quote_message_id)) = insert.quote {
            text.push_str(&format!(
                "\n\nThe user quoted a message: chat_id={quote_chat_id}, message_id={quote_message_id}. Call get_message to read it before answering; don't page through get_recent_messages to find it."
            ));
        }
        emit(AiEvent::EntryAdd(AiActivityEntry {
            id: next_id("user"),
            kind: "user".into(),
            text: insert.text.clone(),
            status: "ok".into(),
            ..Default::default()
        }));
        history.push(ChatMessage {
            role: "user".into(),
            text,
            attachments: insert.images,
            ..Default::default()
        });
    }
    true
}

/// 历史裁剪：>60 条先裁尾部，再从头部删到第一条 user 为止。
pub fn trim_history(history: &mut Vec<ChatMessage>) {
    const MAX_HISTORY: usize = 60;
    if history.len() > MAX_HISTORY {
        let overflow = history.len() - MAX_HISTORY;
        // 压缩摘要固定在队首：裁剪较旧消息时保留它，否则压缩后聊得越久越容易把摘要本身裁掉。
        if history
            .first()
            .is_some_and(super::engine_tools::is_compressed_summary)
        {
            history.drain(1..1 + overflow);
        } else {
            history.drain(0..overflow);
        }
    }
    if let Some(first_user) = history
        .iter()
        .position(|m| m.role == "user" || super::engine_tools::is_compressed_summary(m))
    {
        if first_user > 0 {
            history.drain(0..first_user);
        }
    }
}
struct ModelCall {
    text: String,
    reasoning: String,
    tool_calls: Vec<ChatToolCall>,
    usage: ChatUsage,
    thought_ms: Option<u64>,
    reasoning_meta: Option<Value>,
}

fn empty_call() -> ModelCall {
    ModelCall {
        text: String::new(),
        reasoning: String::new(),
        tool_calls: Vec::new(),
        usage: ChatUsage::default(),
        thought_ms: None,
        reasoning_meta: None,
    }
}

fn call_model(
    cfg: &TurnConfig,
    messages: &[ChatMessage],
    schema: &[Value],
    emit: &mut dyn FnMut(AiEvent),
    cancel: &AtomicBool,
) -> Result<ModelCall, String> {
    let tool_ids: Vec<Value> = schema.to_vec();
    // 自定义请求头先解析：非法行让本轮失败并回一条可见错误（V3），
    // 不在发请求时才 panic / 静默丢掉用户的设置。
    let custom_headers = crate::ai::protocol::parse_custom_headers(&cfg.headers)?;
    let mut attempt = 0usize;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(empty_call());
        }
        let mut live_text = String::new();
        let mut live_reason = String::new();
        let mut text_id = String::new();
        let mut think_id = String::new();
        let mut added: Vec<String> = Vec::new();
        let mut tool_entries: std::collections::HashMap<String, String> = Default::default();
        let mut tool_args: std::collections::HashMap<String, String> = Default::default();
        let sent_at = Instant::now();
        let mut last_reason_at: Option<Instant> = None;
        let mut received = false;
        let client = ChatClient {
            format: Format::of_index(cfg.format),
            endpoint: &cfg.endpoint,
            api_key: &cfg.api_key,
            model: &cfg.model,
            tools: &tool_ids,
            effort: cfg.effort.as_deref(),
            max_output_tokens: cfg.max_output,
            hosted_web_search: cfg.hosted_web_search,
            headers: &custom_headers,
        };
        let mut emit_stream = |event: ChatStreamEvent| -> Result<(), String> {
            received = true;
            match event {
                ChatStreamEvent::TextDelta { delta, .. } => {
                    live_text.push_str(&delta);
                    if text_id.is_empty() {
                        text_id = next_id("out");
                        added.push(text_id.clone());
                        emit(AiEvent::EntryAdd(AiActivityEntry {
                            id: text_id.clone(),
                            kind: "output".into(),
                            text: live_text.clone(),
                            status: "running".into(),
                            ..Default::default()
                        }));
                    } else {
                        emit(AiEvent::EntryUpdate {
                            id: text_id.clone(),
                            patch: EntryPatch::TextDelta(delta),
                        });
                    }
                }
                ChatStreamEvent::ReasoningDelta { delta, .. } => {
                    live_reason.push_str(&delta);
                    last_reason_at = Some(Instant::now());
                    if think_id.is_empty() {
                        think_id = next_id("think");
                        added.push(think_id.clone());
                        emit(AiEvent::EntryAdd(AiActivityEntry {
                            id: think_id.clone(),
                            kind: "thinking".into(),
                            text: live_reason.clone(),
                            status: "running".into(),
                            ..Default::default()
                        }));
                    } else {
                        emit(AiEvent::EntryUpdate {
                            id: think_id.clone(),
                            patch: EntryPatch::TextDelta(delta),
                        });
                    }
                }
                ChatStreamEvent::ToolInputStart { id, tool_name } => {
                    let entry_id = tool_entry_id(&id);
                    tool_entries.insert(id.clone(), entry_id.clone());
                    tool_args.insert(id, String::new());
                    added.push(entry_id.clone());
                    emit(AiEvent::EntryAdd(AiActivityEntry {
                        id: entry_id,
                        kind: "tool".into(),
                        text: tool_name,
                        status: "running".into(),
                        ..Default::default()
                    }));
                }
                ChatStreamEvent::ToolInputDelta { id, delta } => {
                    let accum = tool_args.entry(id.clone()).or_default();
                    accum.push_str(&delta);
                    if let Some(entry_id) = tool_entries.get(&id).cloned() {
                        emit(AiEvent::EntryUpdate {
                            id: entry_id,
                            // 工具入参只能整段发：调用参数必须完整才能解析。
                            patch: EntryPatch::Input(accum.clone()),
                        });
                    }
                }
                _ => {}
            }
            Ok(())
        };
        let result = client.stream(messages, cancel, &mut emit_stream);
        let reply = match result {
            Ok(reply) => {
                if !cancel.load(Ordering::Relaxed) {
                    if let Err(error) = has_reply_content(&reply) {
                        if !received && attempt == 0 {
                            return generate_once(cfg, messages, &tool_ids, emit);
                        }
                        return Err(error);
                    }
                }
                reply
            }
            Err(error) => {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(empty_call());
                }
                if !received && attempt == 0 {
                    return generate_once(cfg, messages, &tool_ids, emit);
                }
                if attempt >= MAX_STREAM_RETRIES {
                    return Err(error);
                }
                emit(AiEvent::EntriesRemove(added.clone()));
                emit(AiEvent::EntryAdd(AiActivityEntry {
                    id: next_id("retry"),
                    kind: "output".into(),
                    text: format!(
                        "请求中断，正在重试（{}/{}）：{}",
                        attempt + 1,
                        MAX_STREAM_RETRIES,
                        error
                    ),
                    status: "error".into(),
                    ..Default::default()
                }));
                attempt += 1;
                continue;
            }
        };
        let thought_ms = last_reason_at.map(|at| {
            let ms = at.saturating_duration_since(sent_at).as_millis() as u64;
            ms.max(1)
        });
        if !text_id.is_empty() {
            emit(AiEvent::EntryUpdate {
                id: text_id.clone(),
                patch: EntryPatch::Text(reply.text.clone()),
            });
            emit(AiEvent::EntryUpdate {
                id: text_id,
                patch: EntryPatch::Status("ok".into()),
            });
        } else if !reply.text.is_empty() {
            emit(AiEvent::EntryAdd(AiActivityEntry {
                id: next_id("out"),
                kind: "output".into(),
                text: reply.text.clone(),
                status: "ok".into(),
                ..Default::default()
            }));
        }
        if !think_id.is_empty() {
            emit(AiEvent::EntryUpdate {
                id: think_id.clone(),
                patch: EntryPatch::Text(reply.reasoning.clone()),
            });
            emit(AiEvent::EntryUpdate {
                id: think_id.clone(),
                patch: EntryPatch::Status("ok".into()),
            });
            emit(AiEvent::EntryUpdate {
                id: think_id,
                patch: EntryPatch::ThoughtMs(thought_ms),
            });
        } else if !reply.reasoning.is_empty() {
            emit(AiEvent::EntryAdd(AiActivityEntry {
                id: next_id("think"),
                kind: "thinking".into(),
                text: reply.reasoning.clone(),
                status: "ok".into(),
                thought_ms,
                ..Default::default()
            }));
        }
        // 供应商侧执行的工具（Responses 的 web_search_call 等）在流里也会先发
        // ToolInputStart，活动条已经画成 running；流结束后必须补 ok，否则搜索跑完了
        // 工具条还一直转圈（非流式路径不建这个条目，所以只在流式这里收尾）。
        for call in reply
            .tool_calls
            .iter()
            .filter(|call| call.provider_executed == Some(true))
        {
            if let Some(entry_id) = tool_entries.get(&call.id) {
                emit(AiEvent::EntryUpdate {
                    id: entry_id.clone(),
                    patch: EntryPatch::Status("ok".into()),
                });
                let detail = serde_json::to_string(&call.arguments).unwrap_or_default();
                if !detail.is_empty() && detail != "{}" {
                    emit(AiEvent::EntryUpdate {
                        id: entry_id.clone(),
                        patch: EntryPatch::Output(detail),
                    });
                }
            }
        }
        for call in reply
            .tool_calls
            .iter()
            .filter(|c| c.provider_executed != Some(true))
        {
            let entry_id = tool_entries
                .get(&call.id)
                .cloned()
                .unwrap_or_else(|| tool_entry_id(&call.id));
            if !tool_entries.contains_key(&call.id) {
                emit(AiEvent::EntryAdd(AiActivityEntry {
                    id: entry_id.clone(),
                    kind: "tool".into(),
                    text: call.name.clone(),
                    status: "running".into(),
                    ..Default::default()
                }));
            }
            emit(AiEvent::EntryUpdate {
                id: entry_id,
                patch: EntryPatch::Input(
                    serde_json::to_string_pretty(&call.arguments).unwrap_or_default(),
                ),
            });
        }
        return Ok(ModelCall {
            text: reply.text,
            reasoning: reply.reasoning,
            tool_calls: reply.tool_calls,
            usage: reply.usage,
            thought_ms,
            reasoning_meta: reply.reasoning_meta,
        });
    }
}

/// 流式完全起不来时的兜底：一次性请求（活动条在这里一次性补齐条目）。
fn generate_once(
    cfg: &TurnConfig,
    messages: &[ChatMessage],
    tools: &[Value],
    emit: &mut dyn FnMut(AiEvent),
) -> Result<ModelCall, String> {
    let custom_headers = crate::ai::protocol::parse_custom_headers(&cfg.headers)?;
    let client = ChatClient {
        format: Format::of_index(cfg.format),
        endpoint: &cfg.endpoint,
        api_key: &cfg.api_key,
        model: &cfg.model,
        tools,
        effort: cfg.effort.as_deref(),
        max_output_tokens: cfg.max_output,
        hosted_web_search: cfg.hosted_web_search,
        headers: &custom_headers,
    };
    let reply = client.generate(messages)?;
    has_reply_content(&reply)?;
    if !reply.reasoning.is_empty() {
        emit(AiEvent::EntryAdd(AiActivityEntry {
            id: next_id("think"),
            kind: "thinking".into(),
            text: reply.reasoning.clone(),
            status: "ok".into(),
            ..Default::default()
        }));
    }
    if !reply.text.is_empty() {
        emit(AiEvent::EntryAdd(AiActivityEntry {
            id: next_id("out"),
            kind: "output".into(),
            text: reply.text.clone(),
            status: "ok".into(),
            ..Default::default()
        }));
    }
    for call in reply
        .tool_calls
        .iter()
        .filter(|c| c.provider_executed != Some(true))
    {
        emit(AiEvent::EntryAdd(AiActivityEntry {
            id: tool_entry_id(&call.id),
            kind: "tool".into(),
            text: call.name.clone(),
            input: Some(serde_json::to_string_pretty(&call.arguments).unwrap_or_default()),
            status: "running".into(),
            ..Default::default()
        }));
    }
    Ok(ModelCall {
        text: reply.text,
        reasoning: reply.reasoning,
        tool_calls: reply.tool_calls,
        usage: reply.usage,
        thought_ms: None,
        reasoning_meta: reply.reasoning_meta,
    })
}

/// 模型必须给出正文或至少一个由客户端执行的工具调用；全空回复按失败处理，
/// 不能让界面弹出「本轮完成」却什么都没显示。
fn has_reply_content(reply: &ChatReply) -> Result<(), String> {
    let has_text = !reply.text.trim().is_empty();
    let has_client_tool = reply
        .tool_calls
        .iter()
        .any(|call| call.provider_executed != Some(true));
    if has_text || has_client_tool {
        Ok(())
    } else {
        Err("AI 对话失败: 模型返回了空回复（没有正文或工具调用）".to_string())
    }
}

fn record_usage(
    cfg: &TurnConfig,
    host: &mut dyn AiHost,
    messages: &[ChatMessage],
    called: &ModelCall,
) {
    let mut usage = called.usage.clone();
    if usage.input_tokens.is_none() || usage.output_tokens.is_none() {
        let prompt_text = serde_json::to_string(messages).unwrap_or_default();
        let (cjk, other) = tools::estimate_tokens_cjk(&prompt_text);
        usage
            .input_tokens
            .get_or_insert(tools::estimate_tokens(cjk, other));
        let completion = format!("{}{}", called.text, called.reasoning);
        let (cjk, other) = tools::estimate_tokens_cjk(&completion);
        usage
            .output_tokens
            .get_or_insert(tools::estimate_tokens(cjk, other));
    }
    let _ = host.call(HostRequest::RecordUsage {
        chat_id: cfg.chat_id,
        conversation_id: cfg.conversation_id.clone(),
        usage,
        context_length: Some(cfg.context_length).filter(|v| *v > 0),
    });
}

pub struct ToolCtx {
    pub chat_id: i64,
    pub conversation_id: String,
    pub thread: Option<ThreadRef>,
    pub pending_images: Vec<String>,
}

fn dispatch_tool(
    cfg: &TurnConfig,
    host: &mut dyn AiHost,
    ctx: &mut ToolCtx,
    mcp: &mut super::mcp::McpPool,
    call: &ChatToolCall,
    emit: &mut dyn FnMut(AiEvent),
    history: &mut Vec<ChatMessage>,
) -> tools::ToolReply {
    let mut args = match &call.arguments {
        Value::Object(map) => map.clone(),
        Value::Null => serde_json::Map::new(),
        other => {
            return tools::ToolReply::Error {
                code: "invalid_args",
                message: format!("arguments 不是 JSON 对象: {other}"),
                issues: Vec::new(),
            }
        }
    };
    if call.name.starts_with("mcp__") {
        if !mcp.has_tool(&call.name) {
            return tools::ToolReply::Error {
                code: "unknown_tool",
                message: format!("未知 MCP 工具：{}", call.name),
                issues: Vec::new(),
            };
        }
        if !mcp.auto_approve(&call.name) {
            if cfg.approval_policy == "never" {
                return tools::ToolReply::Error {
                    code: "denied",
                    message: "当前审核策略为 never：需要审核的调用一律拒绝".into(),
                    issues: Vec::new(),
                };
            }
            if !cfg.skip_approval.iter().any(|name| name == &call.name) {
                let label = mcp.label(&call.name).unwrap_or_else(|| call.name.clone());
                let title = format!("调用 MCP 工具「{label}」");
                let reason = mcp_args_text(&args);
                if let Err(reply) = run_approval(cfg, host, emit, title, reason, "raw") {
                    return reply;
                }
            }
        }
        return match mcp.call(&call.name, &Value::Object(args)) {
            Ok(value) => tools::ToolReply::Result(value),
            Err(message) => tools::ToolReply::Error {
                code: "mcp_error",
                message,
                issues: Vec::new(),
            },
        };
    }
    let Some(meta) = tools::get_tool(&call.name) else {
        return tools::ToolReply::Error {
            code: "unknown_tool",
            message: format!("未知工具：{}", call.name),
            issues: Vec::new(),
        };
    };
    tools::normalize_numeric_args(meta, &mut args);
    let issues = tools::validate_args(meta, &args);
    if !issues.is_empty() {
        return tools::ToolReply::Error {
            code: "invalid_args",
            message: format!("参数不合法：{}", issues.join("；")),
            issues,
        };
    }
    // 语义层预校验（MarkdownV2 / thread_id / quote）必须在审核之前：不让用户为一次注定失败的调用白批卡片。
    let semantic = super::engine_tools::precheck(cfg, host, ctx, meta.name, &args);
    if !semantic.is_empty() {
        return tools::ToolReply::Error {
            code: "invalid_args",
            message: format!("参数不合法：{}", semantic.join("；")),
            issues: semantic,
        };
    }
    if meta.needs_approval {
        if cfg.approval_policy == "never" {
            return tools::ToolReply::Error {
                code: "denied",
                message: "当前审核策略为 never：需要审核的调用一律拒绝".into(),
                issues: Vec::new(),
            };
        }
        if !cfg.skip_approval.iter().any(|name| name == meta.name) {
            let chat_id = args.get("chat_id").and_then(Value::as_i64);
            let chat_title = chat_id.and_then(|chat_id| {
                host.call(HostRequest::Snapshot {
                    kind: SnapshotKind::ChatTitle,
                    arg: chat_id,
                })
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
            });
            let title = tools::summary(meta, &args, &|id| {
                if Some(id) == chat_id {
                    chat_title.clone()
                } else {
                    None
                }
            });
            let reason = args
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let risk = match meta.risk {
                Some(tools::ToolRisk::Send) => "send",
                Some(tools::ToolRisk::Modify) => "modify",
                Some(tools::ToolRisk::Destructive) => "destructive",
                Some(tools::ToolRisk::Raw) => "raw",
                None => "raw",
            };
            if let Err(reply) = run_approval(cfg, host, emit, title, reason, risk) {
                return reply;
            }
        }
    }
    if meta.name == "compress_context" {
        // 通用上下文压缩：直接改当前会话历史（本步之后 engine 会保存并把工具结果回填给模型）。
        return super::engine_tools::compress_context_history(history, &args);
    }
    super::engine_tools::execute(cfg, host, ctx, &call.name, &args)
}

/// 弹审核卡片并等待结果。policy = never 时直接拒绝；用户拒绝 / 通道出错都带明确错误。
fn run_approval(
    cfg: &TurnConfig,
    host: &mut dyn AiHost,
    emit: &mut dyn FnMut(AiEvent),
    title: String,
    reason: String,
    risk: &'static str,
) -> Result<(), tools::ToolReply> {
    if cfg.approval_policy == "never" {
        return Err(tools::ToolReply::Error {
            code: "denied",
            message: "当前审核策略为 never：需要审核的调用一律拒绝".into(),
            issues: Vec::new(),
        });
    }
    emit(AiEvent::ApprovalShow {
        title: title.clone(),
        reason: reason.clone(),
    });
    let granted = host.approval(&title, &reason, risk);
    emit(AiEvent::ApprovalHide);
    match granted {
        Ok(true) => Ok(()),
        Ok(false) => Err(tools::ToolReply::Error {
            code: "denied",
            message: "审核未通过：用户拒绝。不要换参数、换工具或用别的路径再试同一个操作；等用户明确同意后再来。".into(),
            issues: Vec::new(),
        }),
        Err(message) => Err(tools::ToolReply::Error {
            code: "denied",
            message: format!("审核通道出错：{message}"),
            issues: Vec::new(),
        }),
    }
}

/// MCP 工具没有 `reason` 参数：审核卡片的原因行展示参数 JSON（过长截断）。
fn mcp_args_text(args: &serde_json::Map<String, Value>) -> String {
    if args.is_empty() {
        return "无参数".to_string();
    }
    let text = serde_json::to_string(args).unwrap_or_default();
    let mut out: String = text.chars().take(300).collect();
    if text.chars().count() > 300 {
        out.push('…');
    }
    format!("参数：{out}")
}

fn next_id(prefix: &str) -> String {
    use std::sync::atomic::AtomicU64;
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{prefix}-{ms}-{seq}")
}

fn tool_entry_id(call_id: &str) -> String {
    format!("tool-{call_id}")
}
