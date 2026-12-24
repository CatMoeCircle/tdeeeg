//! OpenAI 两套协议：Responses（`/responses`）与 Chat Completions（`/chat/completions`）。
//!
//! 两边的思考链形状不一样，这里都收：
//! - Responses：`response.reasoning_text.delta`（DeepSeek / MiMo 等，`summary[]` 空）与
//!   `response.reasoning_summary_text.delta`（OpenAI 自家）都算思考；
//! - Chat：`delta.reasoning_content`（DeepSeek）、`delta.reasoning`（OpenRouter 等）、
//!   `delta.reasoning_details[].text` 依次兜底。

use serde_json::{json, Value};

use crate::ai::protocol::prompt;
use crate::ai::protocol::sse::Event;
use crate::ai::protocol::{
    s_field, u_field, ChatClient, ChatMessage, ChatReply, ChatStreamEvent, ChatToolCall, ChatUsage,
    Emit,
};

/* ===================== Chat Completions ===================== */

/// 推理模型的 `max_tokens` 已改名：老模型叫 max_tokens，o* / gpt-5 系只认 max_completion_tokens。
fn chat_token_key(model: &str) -> &'static str {
    let m = model.to_ascii_lowercase();
    if m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4") || m.starts_with("gpt-5") {
        "max_completion_tokens"
    } else {
        "max_tokens"
    }
}

pub fn chat_body(c: &ChatClient, messages: &[ChatMessage], stream: bool) -> Result<Value, String> {
    let mut body = json!({
        "model": c.model,
        "messages": chat_messages(messages),
        "stream": stream,
    });
    if stream {
        // 没有它，OpenAI 兼容实现大多不回 usage
        body["stream_options"] = json!({ "include_usage": true });
    }
    if let Some(n) = c.max_output_tokens {
        body[chat_token_key(c.model)] = json!(n);
    }
    let specs = prompt::tool_specs(c.tools)?;
    if !specs.is_empty() {
        let tools: Vec<Value> = specs
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
                })
            })
            .collect();
        body["tools"] = json!(tools);
        body["tool_choice"] = json!("auto");
    }
    if let Some(e) = c.effort_on() {
        body["reasoning_effort"] = json!(e);
    }
    Ok(body)
}

fn chat_messages(messages: &[ChatMessage]) -> Vec<Value> {
    let mut out = Vec::new();
    for m in messages {
        match m.role.as_str() {
            "system" => out.push(json!({ "role": "system", "content": m.text })),
            "user" => {
                let images: Vec<String> = m
                    .attachments
                    .iter()
                    .filter_map(|p| prompt::image_data_url(p))
                    .collect();
                let content = if images.is_empty() {
                    json!(m.text)
                } else {
                    let mut parts: Vec<Value> = Vec::new();
                    if !m.text.is_empty() {
                        parts.push(json!({ "type": "text", "text": m.text }));
                    }
                    for url in images {
                        parts.push(json!({ "type": "image_url", "image_url": { "url": url } }));
                    }
                    json!(parts)
                };
                out.push(json!({ "role": "user", "content": content }));
            }
            "assistant" => {
                let mut msg = json!({ "role": "assistant" });
                msg["content"] = if m.text.is_empty() {
                    Value::Null
                } else {
                    json!(m.text)
                };
                if !m.tool_calls.is_empty() {
                    let calls: Vec<Value> = m
                        .tool_calls
                        .iter()
                        .filter(|c| c.provider_executed != Some(true))
                        .map(|c| {
                            json!({
                                "id": c.id,
                                "type": "function",
                                "function": {
                                    "name": c.name,
                                    "arguments": tool_args_json(&c.arguments),
                                }
                            })
                        })
                        .collect();
                    if !calls.is_empty() {
                        msg["tool_calls"] = json!(calls);
                    }
                }
                out.push(msg);
            }
            "tool" => out.push(json!({
                "role": "tool",
                "tool_call_id": m.tool_call_id,
                "content": m.text,
            })),
            // 未知角色：不发（历史被外部改坏时别整轮失败）
            _ => {}
        }
    }
    out
}

/// Chat Completions 流式累积
#[derive(Default)]
pub struct ChatStream {
    reply: ChatReply,
    text_open: bool,
    reasoning_open: bool,
    /// 按 index 累积（OpenAI 用 index 标同一个调用的分段）
    calls: Vec<CallAcc>,
}

#[derive(Default)]
struct CallAcc {
    id: String,
    name: String,
    args: String,
    started: bool,
}

impl ChatStream {
    pub fn on_event(&mut self, ev: &Event, emit: Emit<'_>) -> Result<(), String> {
        let data = ev.data.trim();
        if data.is_empty() || data == "[DONE]" {
            return Ok(());
        }
        let v: Value = ev
            .json()
            .ok_or_else(|| "AI 对话失败: 流式数据不是 JSON".to_string())?;
        if let Some(err) = v.get("error").filter(|err| !err.is_null()) {
            let msg = err
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("own.common.unknown_error");
            return Err(format!("AI 对话失败: {msg}"));
        }
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
            self.reply.usage = chat_usage(u);
        }
        let Some(choice) = v
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|c| c.first())
        else {
            return Ok(());
        };
        let Some(delta) = choice.get("delta") else {
            return Ok(());
        };

        // 思考：reasoning_content → reasoning → reasoning_details[].text
        let rc = s_field(delta, "reasoning_content");
        let r = s_field(delta, "reasoning");
        let reasoning = if !rc.is_empty() {
            Some(rc.to_string())
        } else if !r.is_empty() {
            Some(r.to_string())
        } else {
            delta
                .get("reasoning_details")
                .and_then(|d| d.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|d| d.get("text").and_then(|t| t.as_str()))
                        .collect::<String>()
                })
                .filter(|s| !s.is_empty())
        };
        if let Some(text) = reasoning {
            if !self.reasoning_open {
                self.reasoning_open = true;
                emit(ChatStreamEvent::ReasoningStart {
                    id: "reasoning".into(),
                })?;
            }
            self.reply.reasoning.push_str(&text);
            emit(ChatStreamEvent::ReasoningDelta {
                id: "reasoning".into(),
                delta: text,
            })?;
        }

        if let Some(text) = delta
            .get("content")
            .and_then(|c| c.as_str())
            .filter(|s| !s.is_empty())
        {
            if !self.text_open {
                self.text_open = true;
                emit(ChatStreamEvent::TextStart { id: "text".into() })?;
            }
            self.reply.text.push_str(text);
            emit(ChatStreamEvent::TextDelta {
                id: "text".into(),
                delta: text.to_string(),
            })?;
        }

        if let Some(calls) = delta.get("tool_calls").and_then(|c| c.as_array()) {
            for (i, c) in calls.iter().enumerate() {
                let idx = c
                    .get("index")
                    .and_then(|x| x.as_u64())
                    .map(|x| x as usize)
                    .unwrap_or(i);
                while self.calls.len() <= idx {
                    self.calls.push(CallAcc::default());
                }
                let acc = &mut self.calls[idx];
                if let Some(id) = c.get("id").and_then(|x| x.as_str()) {
                    if !id.is_empty() && acc.id.is_empty() {
                        acc.id = id.to_string();
                    }
                }
                if let Some(f) = c.get("function") {
                    if let Some(name) = f.get("name").and_then(|x| x.as_str()) {
                        if acc.name.is_empty() {
                            acc.name = name.to_string();
                        }
                    }
                    if let Some(args) = f.get("arguments").and_then(|x| x.as_str()) {
                        acc.args.push_str(args);
                        let id = tool_event_id(acc, idx);
                        if !acc.started {
                            acc.started = true;
                            emit(ChatStreamEvent::ToolInputStart {
                                id: id.clone(),
                                tool_name: acc.name.clone(),
                            })?;
                        }
                        emit(ChatStreamEvent::ToolInputDelta {
                            id,
                            delta: args.to_string(),
                        })?;
                    }
                }
                if !acc.started && !acc.name.is_empty() {
                    acc.started = true;
                    let id = tool_event_id(acc, idx);
                    emit(ChatStreamEvent::ToolInputStart {
                        id,
                        tool_name: acc.name.clone(),
                    })?;
                }
            }
        }
        Ok(())
    }

    pub fn finish(mut self) -> ChatReply {
        for (i, acc) in self.calls.into_iter().enumerate() {
            if acc.id.is_empty() && acc.name.is_empty() {
                continue;
            }
            self.reply.tool_calls.push(ChatToolCall {
                id: if acc.id.is_empty() {
                    format!("call_{i}")
                } else {
                    acc.id
                },
                name: acc.name,
                arguments: parse_args(&acc.args),
                provider_executed: None,
            });
        }
        self.reply
    }
}

fn tool_event_id(acc: &CallAcc, idx: usize) -> String {
    if acc.id.is_empty() {
        format!("call_{idx}")
    } else {
        acc.id.clone()
    }
}

pub fn parse_chat_reply(v: &Value) -> Result<ChatReply, String> {
    if let Some(err) = v.get("error").filter(|err| !err.is_null()) {
        let msg = err
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("own.common.unknown_error");
        return Err(format!("AI 对话失败: {msg}"));
    }
    let mut reply = ChatReply::default();
    if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
        reply.usage = chat_usage(u);
    }
    let Some(choice) = v
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|c| c.first())
    else {
        return Ok(reply);
    };
    let msg = choice.get("message").cloned().unwrap_or_else(|| json!({}));
    reply.text = s_field(&msg, "content").to_string();
    reply.reasoning = {
        let rc = s_field(&msg, "reasoning_content");
        if !rc.is_empty() {
            rc.to_string()
        } else {
            s_field(&msg, "reasoning").to_string()
        }
    };
    for (i, c) in msg
        .get("tool_calls")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
        .enumerate()
    {
        let f = c.get("function").cloned().unwrap_or_else(|| json!({}));
        reply.tool_calls.push(ChatToolCall {
            id: c
                .get("id")
                .and_then(|x| x.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("call_{i}")),
            name: s_field(&f, "name").to_string(),
            arguments: parse_args(s_field(&f, "arguments")),
            provider_executed: None,
        });
    }
    Ok(reply)
}

fn chat_usage(u: &Value) -> ChatUsage {
    ChatUsage {
        input_tokens: u_field(u, "prompt_tokens"),
        output_tokens: u_field(u, "completion_tokens"),
        cached_tokens: u
            .get("prompt_tokens_details")
            .and_then(|d| u_field(d, "cached_tokens"))
            .or_else(|| u_field(u, "prompt_cache_hit_tokens")),
        cache_write_tokens: u
            .get("prompt_tokens_details")
            .and_then(|d| u_field(d, "cache_write_tokens")),
    }
}

/* ===================== Responses ===================== */

pub fn responses_body(
    c: &ChatClient,
    messages: &[ChatMessage],
    stream: bool,
) -> Result<Value, String> {
    let mut body = json!({
        "model": c.model,
        "input": responses_items(messages),
        "stream": stream,
    });
    if c.effort_on().is_some() {
        // 不落 OpenAI 侧：思考块靠 encrypted_content 回传（见 include）。
        // 只有要思考时才发这两个字段 —— 别的实现未必认，无关的字段能不发就不发。
        body["store"] = json!(false);
        body["include"] = json!(["reasoning.encrypted_content"]);
    }
    if let Some(n) = c.max_output_tokens {
        body["max_output_tokens"] = json!(n);
    }
    let specs = prompt::tool_specs(c.tools)?;
    if !specs.is_empty() {
        let mut tools: Vec<Value> = specs
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters,
                })
            })
            .collect();
        if c.hosted_web_search {
            tools.push(json!({ "type": "web_search", "external_web_access": true }));
        }
        body["tools"] = json!(tools);
        body["tool_choice"] = json!("auto");
    } else if c.hosted_web_search {
        body["tools"] = json!([{ "type": "web_search", "external_web_access": true }]);
    }
    if let Some(e) = c.effort_on() {
        // summary 要显式要，否则 OpenAI 的推理模型只回正文；effort 决定想多久
        body["reasoning"] = json!({ "effort": e, "summary": "auto" });
    }
    Ok(body)
}

fn responses_items(messages: &[ChatMessage]) -> Vec<Value> {
    let mut out = Vec::new();
    for m in messages {
        match m.role.as_str() {
            "system" => out.push(json!({ "role": "system", "content": m.text })),
            "user" => {
                let mut parts: Vec<Value> = Vec::new();
                if !m.text.is_empty() || m.attachments.is_empty() {
                    parts.push(json!({ "type": "input_text", "text": m.text }));
                }
                for p in &m.attachments {
                    if let Some(url) = prompt::image_data_url(p) {
                        parts.push(json!({ "type": "input_image", "image_url": url }));
                    }
                }
                out.push(json!({ "role": "user", "content": parts }));
            }
            "assistant" => {
                // 思考块要在正文 / 工具调用之前；store:false 下没有 encrypted_content 的
                // reasoning item 供应商会直接 400（MiMo 就只回 itemId 不回加密内容），
                // 所以两个凭据齐全才回传，缺一个就只发正文。
                let item_id = m
                    .provider_meta
                    .as_ref()
                    .and_then(|meta| meta.get("itemId"))
                    .and_then(|v| v.as_str());
                let encrypted = m
                    .provider_meta
                    .as_ref()
                    .and_then(|meta| meta.get("encryptedContent"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                if !text_is_empty(&m.reasoning) {
                    if let (Some(id), Some(enc)) = (item_id, encrypted) {
                        out.push(json!({
                            "type": "reasoning",
                            "id": id,
                            "encrypted_content": enc,
                            "summary": [{ "type": "summary_text", "text": m.reasoning }],
                        }));
                    }
                }
                if !m.text.is_empty() {
                    out.push(json!({
                        "role": "assistant",
                        "content": [{ "type": "output_text", "text": m.text }],
                    }));
                }
                for c in m
                    .tool_calls
                    .iter()
                    .filter(|c| c.provider_executed != Some(true))
                {
                    out.push(json!({
                        "type": "function_call",
                        "call_id": c.id,
                        "name": c.name,
                        "arguments": tool_args_json(&c.arguments),
                    }));
                }
            }
            "tool" => out.push(json!({
                "type": "function_call_output",
                "call_id": m.tool_call_id,
                "output": m.text,
            })),
            _ => {}
        }
    }
    out
}

fn text_is_empty(s: &str) -> bool {
    s.trim().is_empty()
}

/// 工具参数回传成字符串（历史里的 arguments 一定是对象；坏数据别发 "null" 出去）
fn tool_args_json(v: &Value) -> String {
    if v.is_null() {
        return "{}".into();
    }
    serde_json::to_string(v).unwrap_or_else(|_| "{}".into())
}

/// Responses 流式累积
#[derive(Default)]
pub struct ResponsesStream {
    reply: ChatReply,
    text_open: bool,
    reasoning_open: bool,
    /// item_id → (call_id, name, 参数 JSON 片段)
    calls: std::collections::HashMap<String, (String, String, String)>,
    /// 思考 item id → encrypted_content（`output_item.done` 才给）
    reasoning_items: std::collections::HashMap<String, Option<String>>,
}

impl ResponsesStream {
    pub fn on_event(&mut self, ev: &Event, emit: Emit<'_>) -> Result<(), String> {
        if ev.data.trim().is_empty() {
            return Ok(());
        }
        let v: Value = serde_json::from_str(ev.data.trim())
            .map_err(|e| format!("AI 对话失败: 流式数据不是 JSON: {e}"))?;
        let kind = if ev.event.is_empty() {
            s_field(&v, "type")
        } else {
            ev.event.as_str()
        };
        if kind == "error" || kind == "response.failed" {
            let msg = v
                .pointer("/response/error/message")
                .and_then(|m| m.as_str())
                .or_else(|| {
                    v.get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|m| m.as_str())
                })
                .or_else(|| v.get("message").and_then(|m| m.as_str()))
                .unwrap_or("供应商返回错误");
            return Err(format!("AI 对话失败: {msg}"));
        }
        match kind {
            "response.output_text.delta" => {
                let delta = s_field(&v, "delta");
                if delta.is_empty() {
                    return Ok(());
                }
                if !self.text_open {
                    self.text_open = true;
                    emit(ChatStreamEvent::TextStart { id: "text".into() })?;
                }
                self.reply.text.push_str(delta);
                emit(ChatStreamEvent::TextDelta {
                    id: "text".into(),
                    delta: delta.to_string(),
                })?;
            }
            // DeepSeek / MiMo：原始思考；OpenAI：思考摘要。两者都算思考链
            "response.reasoning_text.delta" | "response.reasoning_summary_text.delta" => {
                let delta = s_field(&v, "delta");
                if delta.is_empty() {
                    return Ok(());
                }
                if let Some(id) = v.get("item_id").and_then(|x| x.as_str()) {
                    self.reasoning_items.entry(id.to_string()).or_insert(None);
                }
                if !self.reasoning_open {
                    self.reasoning_open = true;
                    emit(ChatStreamEvent::ReasoningStart {
                        id: "reasoning".into(),
                    })?;
                }
                self.reply.reasoning.push_str(delta);
                emit(ChatStreamEvent::ReasoningDelta {
                    id: "reasoning".into(),
                    delta: delta.to_string(),
                })?;
            }
            "response.output_item.added" => {
                let Some(item) = v.get("item") else {
                    return Ok(());
                };
                match s_field(item, "type") {
                    "function_call" => {
                        let item_id = s_field(item, "id").to_string();
                        if item_id.is_empty() {
                            return Ok(());
                        }
                        let name = s_field(item, "name").to_string();
                        let call_id = {
                            let c = s_field(item, "call_id");
                            if c.is_empty() {
                                item_id.clone()
                            } else {
                                c.to_string()
                            }
                        };
                        self.calls.insert(
                            item_id.clone(),
                            (call_id.clone(), name.clone(), String::new()),
                        );
                        emit(ChatStreamEvent::ToolInputStart {
                            id: call_id,
                            tool_name: name,
                        })?;
                    }
                    "reasoning" => {
                        if let Some(id) = item.get("id").and_then(|x| x.as_str()) {
                            self.reasoning_items.insert(id.to_string(), None);
                        }
                    }
                    _ => {}
                }
            }
            "response.function_call_arguments.delta" => {
                let item_id = s_field(&v, "item_id").to_string();
                let delta = s_field(&v, "delta").to_string();
                // 事件 id 必须与建条目时用的 id 一致（按 toolCallId 对账），
                // 所以这里用 call_id；拿不到才退回 item id。
                if let Some(acc) = self.calls.get_mut(&item_id) {
                    acc.2.push_str(&delta);
                    let id = if acc.0.is_empty() {
                        item_id
                    } else {
                        acc.0.clone()
                    };
                    emit(ChatStreamEvent::ToolInputDelta { id, delta })?;
                }
            }
            "response.output_item.done" => {
                let Some(item) = v.get("item") else {
                    return Ok(());
                };
                match s_field(item, "type") {
                    "function_call" => {
                        let call_id = {
                            let c = s_field(item, "call_id");
                            let i = s_field(item, "id");
                            if !c.is_empty() {
                                c.to_string()
                            } else {
                                i.to_string()
                            }
                        };
                        let args = s_field(item, "arguments").to_string();
                        if !call_id.is_empty()
                            && !self.reply.tool_calls.iter().any(|c| c.id == call_id)
                        {
                            self.reply.tool_calls.push(ChatToolCall {
                                id: call_id,
                                name: s_field(item, "name").to_string(),
                                arguments: parse_args(&args),
                                provider_executed: None,
                            });
                        }
                    }
                    "reasoning" => {
                        if let Some(id) = item.get("id").and_then(|x| x.as_str()) {
                            let enc = item
                                .get("encrypted_content")
                                .and_then(|x| x.as_str())
                                .map(str::to_owned);
                            self.reasoning_items.insert(id.to_string(), enc);
                        }
                        // 没有增量时（有的实现只在 item 里给全量）：补一次
                        let text = reasoning_text_of(item);
                        if self.reply.reasoning.is_empty() && !text.is_empty() {
                            if !self.reasoning_open {
                                self.reasoning_open = true;
                                emit(ChatStreamEvent::ReasoningStart {
                                    id: "reasoning".into(),
                                })?;
                            }
                            self.reply.reasoning.push_str(&text);
                            emit(ChatStreamEvent::ReasoningDelta {
                                id: "reasoning".into(),
                                delta: text,
                            })?;
                        }
                    }
                    _ => {}
                }
            }
            "response.completed" | "response.incomplete" => {
                let resp = v.get("response").cloned().unwrap_or(Value::Null);
                if let Some(u) = resp.get("usage").filter(|u| !u.is_null()) {
                    self.reply.usage = responses_usage(u);
                }
                if let Some(items) = resp.get("output").and_then(|o| o.as_array()) {
                    self.absorb_output(items, emit)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// 从完整的 `output[]` 里补全正文 / 思考 / 工具调用（没有增量流时的兜底）
    fn absorb_output(&mut self, items: &[Value], emit: Emit<'_>) -> Result<(), String> {
        for item in items {
            match s_field(item, "type") {
                "function_call" => {
                    let call_id = {
                        let c = s_field(item, "call_id");
                        let i = s_field(item, "id");
                        if !c.is_empty() {
                            c.to_string()
                        } else {
                            i.to_string()
                        }
                    };
                    if call_id.is_empty() || self.reply.tool_calls.iter().any(|c| c.id == call_id) {
                        continue;
                    }
                    self.reply.tool_calls.push(ChatToolCall {
                        id: call_id,
                        name: s_field(item, "name").to_string(),
                        arguments: parse_args(s_field(item, "arguments")),
                        provider_executed: None,
                    });
                }
                "reasoning" => {
                    if let Some(id) = item.get("id").and_then(|x| x.as_str()) {
                        let enc = item
                            .get("encrypted_content")
                            .and_then(|x| x.as_str())
                            .map(str::to_owned);
                        self.reasoning_items.insert(id.to_string(), enc);
                    }
                    if self.reply.reasoning.is_empty() {
                        let text = reasoning_text_of(item);
                        if !text.is_empty() {
                            if !self.reasoning_open {
                                self.reasoning_open = true;
                                emit(ChatStreamEvent::ReasoningStart {
                                    id: "reasoning".into(),
                                })?;
                            }
                            self.reply.reasoning.push_str(&text);
                            emit(ChatStreamEvent::ReasoningDelta {
                                id: "reasoning".into(),
                                delta: text,
                            })?;
                        }
                    }
                }
                "web_search_call" => {
                    // 供应商侧执行的搜索：标成「已执行」，不 dispatch
                    let id = s_field(item, "id");
                    if !id.is_empty() && !self.reply.tool_calls.iter().any(|c| c.id == id) {
                        self.reply.tool_calls.push(ChatToolCall {
                            id: id.to_string(),
                            name: "web_search".to_string(),
                            arguments: item.get("action").cloned().unwrap_or_else(|| json!({})),
                            provider_executed: Some(true),
                        });
                    }
                }
                "message" => {
                    if self.reply.text.is_empty() {
                        let text = message_text_of(item);
                        if !text.is_empty() {
                            if !self.text_open {
                                self.text_open = true;
                                emit(ChatStreamEvent::TextStart { id: "text".into() })?;
                            }
                            self.reply.text.push_str(&text);
                            emit(ChatStreamEvent::TextDelta {
                                id: "text".into(),
                                delta: text,
                            })?;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn finish(mut self) -> ChatReply {
        // 思考块回传凭据：取第一个带 encrypted_content 的 reasoning item
        if let Some((id, Some(enc))) = self.reasoning_items.iter().find(|(_, v)| v.is_some()) {
            self.reply.reasoning_meta = Some(json!({ "itemId": id, "encryptedContent": enc }));
        } else if let Some((id, _)) = self.reasoning_items.iter().next() {
            self.reply.reasoning_meta = Some(json!({ "itemId": id }));
        }
        // 没有依赖 output_item.done 的兜底：流里只给了 added + 参数增量
        let streamed: Vec<(String, String, String)> =
            self.calls.into_iter().map(|(_, v)| v).collect();
        for (call_id, name, args) in streamed {
            if call_id.is_empty() || self.reply.tool_calls.iter().any(|c| c.id == call_id) {
                continue;
            }
            self.reply.tool_calls.push(ChatToolCall {
                id: call_id,
                name,
                arguments: parse_args(&args),
                provider_executed: None,
            });
        }
        self.reply
    }
}

pub fn parse_responses_reply(v: &Value) -> Result<ChatReply, String> {
    if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
        let msg = err
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("own.common.unknown_error");
        return Err(format!("AI 对话失败: {msg}"));
    }
    let mut reply = ChatReply::default();
    if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
        reply.usage = responses_usage(u);
    }
    let mut meta = None;
    for item in v
        .get("output")
        .and_then(|o| o.as_array())
        .into_iter()
        .flatten()
    {
        match s_field(item, "type") {
            "message" => reply.text.push_str(&message_text_of(item)),
            "reasoning" => {
                reply.reasoning.push_str(&reasoning_text_of(item));
                if let Some(id) = item.get("id").and_then(|x| x.as_str()) {
                    meta = Some(
                        match item.get("encrypted_content").and_then(|x| x.as_str()) {
                            Some(enc) => json!({ "itemId": id, "encryptedContent": enc }),
                            None => json!({ "itemId": id }),
                        },
                    );
                }
            }
            "function_call" => {
                let call_id = {
                    let c = s_field(item, "call_id");
                    let i = s_field(item, "id");
                    if !c.is_empty() {
                        c.to_string()
                    } else {
                        i.to_string()
                    }
                };
                if call_id.is_empty() {
                    continue;
                }
                reply.tool_calls.push(ChatToolCall {
                    id: call_id,
                    name: s_field(item, "name").to_string(),
                    arguments: parse_args(s_field(item, "arguments")),
                    provider_executed: None,
                });
            }
            _ => {}
        }
    }
    reply.reasoning_meta = meta;
    Ok(reply)
}

/// `message` 输出项的正文：`content[].output_text.text`（也兼容 `text` 直给）
fn message_text_of(item: &Value) -> String {
    let mut out = String::new();
    for part in item
        .get("content")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
    {
        let kind = s_field(part, "type");
        if kind == "output_text" || kind == "text" {
            out.push_str(s_field(part, "text"));
        }
    }
    out
}

/// 思考项正文：优先 `summary[].text`（OpenAI），其次 `content[].text`（DeepSeek/MiMo 的 reasoning_text）
fn reasoning_text_of(item: &Value) -> String {
    for key in ["summary", "content"] {
        let parts = item.get(key).and_then(|c| c.as_array());
        let out: String = parts
            .into_iter()
            .flatten()
            .map(|part| s_field(part, "text"))
            .collect();
        if !out.is_empty() {
            return out;
        }
    }
    String::new()
}

fn responses_usage(u: &Value) -> ChatUsage {
    ChatUsage {
        input_tokens: u_field(u, "input_tokens"),
        output_tokens: u_field(u, "output_tokens"),
        cached_tokens: u
            .get("input_tokens_details")
            .and_then(|d| u_field(d, "cached_tokens")),
        cache_write_tokens: u
            .get("input_tokens_details")
            .and_then(|d| u_field(d, "cache_write_tokens")),
    }
}

fn parse_args(raw: &str) -> Value {
    let raw = raw.trim();
    if raw.is_empty() {
        return json!({});
    }
    serde_json::from_str(raw).unwrap_or_else(|_| {
        // 参数没拼成合法 JSON（截断 / 供应商怪癖）：至少把原文留住，工具层会给出可读错误
        json!({ "_raw": raw })
    })
}
