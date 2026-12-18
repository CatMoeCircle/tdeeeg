//! Mini App SDK 桥：线格式编解码 + 事件白名单 + 频率限制 + 注入脚本。
//!
//! - 页面 → 宿主（window.ipc.postMessage / WebView2 chrome.webview.postMessage）：
//!   首选 wire format 一：JSON 数组 [ "eventType", "eventDataJson" ]；
//!   兼容 wire format 二：SDK 直发的对象 { eventType, eventData }。
//! - 宿主 → 页面：求值 window.Telegram.WebView.receiveEvent(name, dataJson)，
//!   线格式同样是 [ name, dataJson ] 的 JSON 字符串。
//!
//! 安全边界（基础上收紧）：
//! - 只接受已知事件名（白名单），未知事件直接丢弃，不转发、不落日志正文；
//! - 单条消息上限 64 KiB，超过丢弃（防止第三方页面用巨型消息拖垮宿主）；
//! - 事件频率限制（默认 120 条/秒），超限丢弃；
//! - 注入脚本只在顶层文档生效（window.top === window），并屏蔽 requestPointerLock；
//! - sendData 的数据体另有限制（见 MAX_DATA_BYTES），且宿主只允许发一次。

use serde_json::{json, Value};

/// 单条页面消息最大字节数（JSON 文本）。
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
/// 单个事件名最大长度。
pub const MAX_EVENT_NAME_LEN: usize = 64;
/// web_app_data_send 的 data 最大字节数（Telegram 规范 4096）。
pub const MAX_DATA_BYTES: usize = 4096;
/// 默认事件频率上限（条/秒）。
pub const DEFAULT_EVENTS_PER_SECOND: u32 = 120;
/// 频率窗口长度（毫秒）。
pub const RATE_WINDOW_MS: u64 = 1_000;

/// 注入脚本：在文档创建时、页面自身脚本之前执行，只在顶层文档生效。
///
/// 页面消息优先走 wry 提供的 window.ipc.postMessage；WebView2 原生宿主仍可用
/// chrome.webview.postMessage（external.invoke 兜底）。额外屏蔽指针锁定等强权限 API。
/// 注入脚本必须保持自包含 ES5 风格，兼容 WKWebView / WebKitGTK / WebView2。
pub const BRIDGE_SCRIPT: &str = r#"(function () {
  try {
    if (window.top !== window) return;
    // 阻断指针锁定等强权限 API（Mini App 权限由宿主控制）
    Element.prototype.requestPointerLock = undefined;
    // WebView2 没有 external.notify：补一个走原生 message 的通道
    window.external = {
      invoke: function (s) {
        var ipc = window.ipc;
        if (ipc && typeof ipc.postMessage === 'function') {
          try { ipc.postMessage(s); return; } catch (e) {}
        }
        var bridge = window.chrome && window.chrome.webview;
        if (bridge && typeof bridge.postMessage === 'function') {
          try { bridge.postMessage(s); } catch (e) {}
        }
      }
    };
    // SDK 首选 TelegramWebviewProxy；线格式：["eventType","eventData"]
    window.TelegramWebviewProxy = {
      postEvent: function (eventType, eventData) {
        if (window.external && window.external.invoke) {
          window.external.invoke(JSON.stringify([eventType, eventData]));
        }
      }
    };
  } catch (e) {}
})();"#;

/// 已知页面事件白名单（Telegram Web App SDK + 客户端事件）。
///
/// 白名单决定「页面能发什么」：漏掉一个事件，页面发来的消息会被 NotAllowed 静默
/// 丢弃，对应能力的 Promise 永远不 resolve（页面卡在 loading）。所以这里按 SDK 的
/// 完整事件表列全，并且与 lifecycle::page_event / app::miniapp_forward_to_app 的
/// 处理分支一一对应（单测 every_handled_event_is_whitelisted 会检查）。
pub const KNOWN_EVENTS: &[&str] = &[
    // 生命周期 / 主题 / 视口 / 全屏
    "web_app_ready",
    "web_app_close",
    "web_app_request_close",
    "web_app_request_theme",
    "web_app_request_viewport",
    "web_app_request_safe_area",
    "web_app_request_content_safe_area",
    "web_app_expand",
    "web_app_request_fullscreen",
    "web_app_exit_fullscreen",
    "web_app_set_fullscreen",
    "web_app_setup_closing_behavior",
    // 宿主外壳：标题栏 / 底栏 / 按钮
    "web_app_set_header_color",
    "web_app_set_background_color",
    "web_app_set_bottom_bar_color",
    "web_app_setup_back_button",
    "web_app_setup_settings_button",
    "web_app_setup_main_button",
    "web_app_setup_secondary_button",
    // 数据 / 链接 / 授权 / 剪贴板
    "web_app_data_send",
    "web_app_open_link",
    "web_app_open_tg_link",
    "web_app_open_invoice",
    "web_app_open_popup",
    "web_app_switch_inline_query",
    "web_app_request_write_access",
    "web_app_request_phone",
    "web_app_invoke_custom_method",
    "web_app_read_text_from_clipboard",
    "web_app_request_file_download",
    "web_app_send_prepared_message",
    "web_app_share_to_story",
    "web_app_set_emoji_status",
    "web_app_verify_age",
    "web_app_open_location_settings",
    // 主屏 / 扫码（宿主未接入，但必须收下才能回失败）
    "web_app_add_to_home_screen",
    "web_app_check_home_screen",
    "web_app_open_scan_qr_popup",
    "web_app_close_scan_qr_popup",
    // 传感器（桌面端恒失败，要收下并回 *_failed）
    "web_app_start_accelerometer",
    "web_app_start_device_orientation",
    "web_app_start_gyroscope",
    // 生物识别
    "web_app_biometry_get_available",
    "web_app_biometry_request_access",
    "web_app_biometry_update_token",
    "web_app_biometry_open_settings",
    "web_app_biometry_request_auth",
    // 设备 / 安全存储
    "web_app_device_storage_save_key",
    "web_app_device_storage_get_key",
    "web_app_device_storage_clear",
    "web_app_secure_storage_save_key",
    "web_app_secure_storage_get_key",
    "web_app_secure_storage_clear",
    "web_app_secure_storage_restore_key",
];

/// 桥解析错误。宿主对错误的处理一律是「丢弃这条消息」，不影响会话。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    /// 空消息。
    Empty,
    /// 超过 MAX_MESSAGE_BYTES。
    TooLarge,
    /// JSON 结构不是数组 / 对象，或事件名为空。
    Malformed,
    /// 事件名不在白名单。
    NotAllowed,
}

/// 解析后的一条页面事件。
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedEvent {
    pub name: String,
    pub data: Value,
}

/// 事件频率限制器（固定窗口；窗口从第一条被接受的事件开始计时）。
#[derive(Debug, Clone)]
pub struct RateLimiter {
    window_start_ms: u64,
    count: u32,
    limit: u32,
}

impl RateLimiter {
    pub fn new(limit: u32) -> Self {
        Self {
            window_start_ms: 0,
            count: 0,
            limit: limit.max(1),
        }
    }

    /// 是否放行一条事件；超限时返回 false（调用方丢弃）。
    pub fn allow(&mut self, now_ms: u64) -> bool {
        if now_ms.saturating_sub(self.window_start_ms) >= RATE_WINDOW_MS || self.count == 0 {
            self.window_start_ms = now_ms;
            self.count = 0;
        }
        if self.count >= self.limit {
            return false;
        }
        self.count += 1;
        true
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(DEFAULT_EVENTS_PER_SECOND)
    }
}

/// 解析页面消息（不含频率限制）；未知事件返回 NotAllowed。
pub fn parse_page_message(raw: &str) -> Result<ParsedEvent, WireError> {
    if raw.is_empty() {
        return Err(WireError::Empty);
    }
    if raw.len() > MAX_MESSAGE_BYTES {
        return Err(WireError::TooLarge);
    }
    let value: Value = serde_json::from_str(raw).map_err(|_| WireError::Malformed)?;
    let (name, data) = match value {
        // 线格式一：["eventType", "eventDataJson"]（我们的 proxy 序列化）
        Value::Array(items) if items.len() >= 2 => {
            let name = items[0].as_str().ok_or(WireError::Malformed)?.to_owned();
            let data = items[1]
                .as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .unwrap_or_else(|| items[1].clone());
            (name, data)
        }
        // 线格式二：SDK 直发的 { eventType, eventData }
        Value::Object(map) => {
            let name = map
                .get("eventType")
                .and_then(Value::as_str)
                .ok_or(WireError::Malformed)?
                .to_owned();
            let data = map.get("eventData").cloned().unwrap_or(Value::Null);
            (name, data)
        }
        _ => return Err(WireError::Malformed),
    };
    if name.is_empty() || name.len() > MAX_EVENT_NAME_LEN {
        return Err(WireError::Malformed);
    }
    if !KNOWN_EVENTS.contains(&name.as_str()) {
        return Err(WireError::NotAllowed);
    }
    Ok(ParsedEvent { name, data })
}

/// 规范化从 webview message 拿到的文本：WebView2 的 WebMessageAsJson 会把
/// 字符串消息包成 JSON 字面量（带引号），这里去掉一层引号；解析失败按原文处理。
pub fn normalize_web_message(raw_json: &str) -> String {
    serde_json::from_str::<String>(raw_json).unwrap_or_else(|_| raw_json.to_owned())
}

/// 宿主 → 页面的线格式：["name", "<data json>"]。
pub fn encode_event(name: &str, data: &Value) -> String {
    json!([name, data.to_string()]).to_string()
}

/// 宿主 → 页面求值脚本：window.Telegram.WebView.receiveEvent(name, dataJson)。
pub fn receive_event_script(name: &str, data: &Value) -> String {
    format!(
        "window.Telegram && window.Telegram.WebView && window.Telegram.WebView.receiveEvent && window.Telegram.WebView.receiveEvent({}, {});",
        json!(name),
        data
    )
}

/// 校验并取 sendData 的数据体（最长 4096 字节，必须是字符串）。
pub fn parse_data_send(data: &Value) -> Option<&str> {
    let text = data.get("data").and_then(Value::as_str)?;
    if text.is_empty() || text.len() > MAX_DATA_BYTES {
        return None;
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_array_wire_format() {
        let ev = parse_page_message(r#"["web_app_ready", "{}"]"#).unwrap();
        assert_eq!(ev.name, "web_app_ready");
        assert_eq!(ev.data, json!({}));

        let ev = parse_page_message(r#"["web_app_data_send", "{\"data\":\"hello\"}"]"#).unwrap();
        assert_eq!(ev.name, "web_app_data_send");
        assert_eq!(ev.data["data"], "hello");
    }

    #[test]
    fn parses_object_wire_format() {
        let ev = parse_page_message(r#"{"eventType":"web_app_request_theme","eventData":null}"#)
            .unwrap();
        assert_eq!(ev.name, "web_app_request_theme");
        assert_eq!(ev.data, Value::Null);
    }

    #[test]
    fn rejects_malformed_and_unknown() {
        assert_eq!(parse_page_message(""), Err(WireError::Empty));
        assert_eq!(parse_page_message("not json"), Err(WireError::Malformed));
        assert_eq!(parse_page_message("[]"), Err(WireError::Malformed));
        assert_eq!(
            parse_page_message(r#"["", "{}"]"#),
            Err(WireError::Malformed)
        );
        assert_eq!(parse_page_message("42"), Err(WireError::Malformed));
        // 未在白名单的事件直接丢弃（防第三方页面自造宿主事件）。
        assert_eq!(
            parse_page_message(r#"["web_app_execute_shell", "{}"]"#),
            Err(WireError::NotAllowed)
        );
        assert_eq!(
            parse_page_message(r#"{"eventType":"evil_event","eventData":{}}"#),
            Err(WireError::NotAllowed)
        );
        let huge = format!(r#"["web_app_ready","{}"]"#, "x".repeat(MAX_MESSAGE_BYTES));
        assert_eq!(parse_page_message(&huge), Err(WireError::TooLarge));
    }

    #[test]
    fn rate_limiter_allows_burst_then_blocks_and_recovers() {
        let mut limiter = RateLimiter::new(3);
        assert!(limiter.allow(0));
        assert!(limiter.allow(10));
        assert!(limiter.allow(20));
        assert!(!limiter.allow(30), "同一窗口第 4 条应被限流");
        assert!(!limiter.allow(999));
        // 进入下一个 1s 窗口后恢复。
        assert!(limiter.allow(1_000));
    }

    /// 支付 / 扫码 / 分享 / 内联查询的回执事件名必须原样进求值脚本：
    /// 名字写错（例如 invoiceClosed）页面对不上，Promise 就一直挂着。
    #[test]
    fn receipt_events_keep_their_sdk_names() {
        for (name, data) in [
            ("invoice_closed", json!({ "slug": "abc", "status": "paid" })),
            ("scan_qr_popup_closed", json!({ "text": "https://t.me/x" })),
            ("share_to_story_declined", json!({ "error": "UNSUPPORTED" })),
            ("inline_query_switch", json!({ "status": "ok" })),
        ] {
            let script = receive_event_script(name, &data);
            assert!(script.contains(&json!(name).to_string()), "{name} 没进脚本");
            assert!(script.contains("receiveEvent"));
        }
    }

    #[test]
    fn encodes_outbound_events_for_page() {
        let wire = encode_event(
            "theme_changed",
            &json!({"theme_params": {"@type": "themeParameters"}}),
        );
        let parsed: Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(parsed[0], "theme_changed");
        let inner: Value = serde_json::from_str(parsed[1].as_str().unwrap()).unwrap();
        assert_eq!(inner["theme_params"]["@type"], "themeParameters");
    }

    #[test]
    fn normalizes_webview_json_literal() {
        let wrapped = serde_json::to_string(r#"["web_app_ready","{}"]"#).unwrap();
        assert_eq!(normalize_web_message(&wrapped), r#"["web_app_ready","{}"]"#);
        assert_eq!(
            normalize_web_message(r#"["web_app_ready","{}"]"#),
            r#"["web_app_ready","{}"]"#
        );
    }

    #[test]
    fn data_send_is_bounded() {
        assert_eq!(parse_data_send(&json!({ "data": "hi" })), Some("hi"));
        assert_eq!(parse_data_send(&json!({ "data": "" })), None);
        assert_eq!(parse_data_send(&json!({})), None);
        assert_eq!(parse_data_send(&json!({ "data": 1 })), None);
        let long = "a".repeat(MAX_DATA_BYTES + 1);
        assert_eq!(parse_data_send(&json!({ "data": long })), None);
    }

    #[test]
    fn bridge_script_only_touches_top_document() {
        assert!(BRIDGE_SCRIPT.contains("window.top !== window"));
        assert!(BRIDGE_SCRIPT.contains("requestPointerLock = undefined"));
        assert!(BRIDGE_SCRIPT.contains("TelegramWebviewProxy"));
        assert!(BRIDGE_SCRIPT.contains("window.ipc"));
        assert!(BRIDGE_SCRIPT.contains("ipc.postMessage(s)"));
    }
}

#[test]
fn whitelist_has_no_duplicates() {
    let mut seen = std::collections::BTreeSet::new();
    for name in KNOWN_EVENTS {
        assert!(seen.insert(*name), "重复的事件名: {name}");
    }
}

/// 宿主真正处理的事件必须在白名单里，否则页面发来会被 NotAllowed 丢掉
/// （这是「功能写了但用不了」的典型原因）。
#[test]
fn every_handled_event_is_whitelisted() {
    for name in [
        "web_app_ready",
        "web_app_request_theme",
        "web_app_request_viewport",
        "web_app_request_safe_area",
        "web_app_request_content_safe_area",
        "web_app_expand",
        "web_app_close",
        "web_app_request_close",
        "web_app_data_send",
        "web_app_set_header_color",
        "web_app_set_background_color",
        "web_app_set_bottom_bar_color",
        "web_app_setup_back_button",
        "web_app_setup_main_button",
        "web_app_setup_secondary_button",
        "web_app_setup_settings_button",
        "web_app_setup_closing_behavior",
        "web_app_request_fullscreen",
        "web_app_exit_fullscreen",
        "web_app_open_link",
        "web_app_open_invoice",
        "web_app_open_popup",
        "web_app_request_write_access",
        "web_app_request_phone",
        "web_app_invoke_custom_method",
        "web_app_read_text_from_clipboard",
        "web_app_start_accelerometer",
        "web_app_start_device_orientation",
        "web_app_start_gyroscope",
        "web_app_biometry_get_available",
        "web_app_biometry_request_auth",
        "web_app_check_home_screen",
        "web_app_add_to_home_screen",
        "web_app_set_emoji_status",
        "web_app_send_prepared_message",
        "web_app_device_storage_save_key",
        "web_app_device_storage_get_key",
        "web_app_device_storage_clear",
        "web_app_secure_storage_save_key",
        "web_app_secure_storage_get_key",
        "web_app_secure_storage_clear",
        "web_app_secure_storage_restore_key",
        // 支付 / 扫码 / 分享到动态 / 内联查询：App 层实现，但事件本身也必须先进白名单，
        // 否则页面发来的第一条消息就被 NotAllowed 丢掉，页面永远拿不到回执。
        "web_app_open_invoice",
        "web_app_open_scan_qr_popup",
        "web_app_close_scan_qr_popup",
        "web_app_share_to_story",
        "web_app_switch_inline_query",
    ] {
        assert!(
            KNOWN_EVENTS.contains(&name),
            "{name} 没有进白名单：页面发来会被静默丢弃"
        );
    }
}
