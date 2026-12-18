//! 临时调试工具：从本地 TDLib 数据目录里把「收藏」最后一条富文本消息的原始 JSON 导出，
//! 用作富文本渲染的 fixture / 对比数据。
//!
//! 用法（需要先关掉正在跑的客户端，TDLib 数据库不能多进程共享）：
//! ```text
//! TDJSON_DIR=target/debug/bin cargo run --example rich_dump -- run-data/accounts/0 docs/fixtures/saved_rich_message.json
//! ```
//!
//! 只做「读」：打开已登录的账号 → getMe → getChatHistory(自己的 chat_id) → 找
//! messageRichMessage → is_full=false 时补 getFullRichMessage → 落盘。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tdeeeg_lib::tdlib::{TdLib, TdlibConfig};

fn main() {
    let mut args = std::env::args().skip(1);
    let data_dir = PathBuf::from(args.next().unwrap_or_else(|| "run-data/accounts/0".into()));
    let out = PathBuf::from(
        args.next()
            .unwrap_or_else(|| "docs/fixtures/saved_rich_message.json".into()),
    );
    eprintln!(
        "[dump] data_dir={} out={}",
        data_dir.display(),
        out.display()
    );

    let (td, rx) = TdLib::start(&data_dir).expect("TdLib::start 失败");
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut me: Option<i64> = None;
    let mut dumped = false;
    let mut pending_full: Option<(i64, i64, Value)> = None; // (chat_id, message_id, message)

    while Instant::now() < deadline && !dumped {
        let Ok(value) = rx.recv_timeout(Duration::from_millis(500)) else {
            continue;
        };
        let kind = value.get("@type").and_then(Value::as_str).unwrap_or("?");
        let extra = value.get("@extra").and_then(Value::as_str).unwrap_or("");

        match kind {
            "updateAuthorizationState" => {
                let state = value
                    .pointer("/authorization_state/@type")
                    .and_then(Value::as_str)
                    .unwrap_or("?");
                eprintln!("[dump] auth: {state}");
                match state {
                    "authorizationStateWaitTdlibParameters" => {
                        let req = tdeeeg_lib::tdlib::set_tdlib_parameters(
                            &data_dir,
                            &TdlibConfig::default(),
                        )
                        .expect("构建 setTdlibParameters 失败（缺 API 凭据？）");
                        td.send(&req.into_value()).expect("send setTdlibParameters");
                    }
                    "authorizationStateReady" => {
                        td.send(&json!({"@type":"getMe","@extra":"me"})).unwrap();
                    }
                    "authorizationStateWaitPhoneNumber"
                    | "authorizationStateWaitCode"
                    | "authorizationStateWaitPassword" => {
                        eprintln!("[dump] 账号未登录，无法读取收藏；中止");
                        return;
                    }
                    _ => {}
                }
            }
            "user" if extra == "me" => {
                // 先读一次初始值：避免「赋值后立刻覆盖」的未使用赋值告警，
                // 也给重连场景留出「已经拿到 me 就不再改」的语义。
                me = me.or_else(|| value.get("id").and_then(Value::as_i64));
                eprintln!("[dump] me={me:?}");
                if let Some(id) = me {
                    td.send(&json!({
                        "@type":"getChatHistory",
                        "@extra":"hist",
                        "chat_id": id,
                        "from_message_id": 0,
                        "offset": 0,
                        "limit": 30,
                        "only_local": false,
                    }))
                    .unwrap();
                }
            }
            "messages" if extra == "hist" => {
                let Some(messages) = value.get("messages").and_then(Value::as_array) else {
                    continue;
                };
                eprintln!("[dump] history: {} 条", messages.len());
                let mut found = false;
                for msg in messages {
                    let content_type = msg
                        .pointer("/content/@type")
                        .and_then(Value::as_str)
                        .unwrap_or("?");
                    let id = msg.get("id").and_then(Value::as_i64).unwrap_or(0);
                    let full = msg
                        .pointer("/content/message/is_full")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    eprintln!("[dump]   message {id}: {content_type} full={full}");
                    if content_type != "messageRichMessage" || found {
                        continue;
                    }
                    found = true;
                    let chat_id = msg.get("chat_id").and_then(Value::as_i64).unwrap_or(0);
                    if full {
                        write_out(&out, msg);
                        dumped = true;
                    } else {
                        pending_full = Some((chat_id, id, msg.clone()));
                        td.send(&json!({
                            "@type":"getFullRichMessage",
                            "@extra":"full",
                            "chat_id": chat_id,
                            "message_id": id,
                        }))
                        .unwrap();
                    }
                }
                if !found {
                    eprintln!("[dump] 最近 30 条里没有 messageRichMessage");
                    return;
                }
            }
            "richMessage" if extra == "full" => {
                if let Some((_chat_id, _id, mut msg)) = pending_full.take() {
                    if let Some(slot) = msg.pointer_mut("/content/message") {
                        *slot = value.clone();
                    }
                    write_out(&out, &msg);
                    dumped = true;
                }
            }
            "error" => {
                eprintln!("[dump] TDLib error: {value}");
            }
            _ => {}
        }
    }

    if !dumped {
        eprintln!("[dump] 超时或未找到消息");
    }
    // td 在作用域结束时 Drop（先停接收线程再销毁 client）
    drop(td);
}

fn write_out(path: &PathBuf, msg: &Value) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(path, serde_json::to_string_pretty(msg).expect("序列化")).expect("写文件失败");
    let blocks = msg
        .pointer("/content/message/blocks")
        .and_then(Value::as_array)
        .map(|b| b.len())
        .unwrap_or(0);
    eprintln!("[dump] 已写入 {}（blocks={blocks}）", path.display());
}
