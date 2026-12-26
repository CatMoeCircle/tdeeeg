//! Google / 微软 Bing 翻译的免 Key 网页接口。
//!
//! 两个接口都只在后台线程里同步调用（`ureq`），不阻塞 UI；失败返回可读错误，
//! 由调用方按 V3 统一 toast + 日志。响应解析拆成纯函数，单测不依赖网络。
//!
//! - Google：优先 `translate.googleapis.com/translate_a/single?client=gtx`；
//!   部分网络下该域名返回 429，回退到 `clients5.google.com/translate_a/t?client=dict-chrome-ex`。
//! - 微软 Bing：`edge.microsoft.com/translate/translatetext`（Bing / Edge 网页翻译前端
//!   使用的免凭据端点），POST JSON 字符串数组，返回 `[{ translations: [{ text }] }]`。

use std::fmt::Write as _;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::Value;

use super::Provider;

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";
/// 单次 HTTP 请求总超时；Google 主接口用更短的超时，给回退接口留时间。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const GOOGLE_PRIMARY_TIMEOUT: Duration = Duration::from_secs(4);

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .user_agent(BROWSER_UA)
            .timeout_connect(Duration::from_secs(4))
            .timeout(REQUEST_TIMEOUT)
            .build()
    })
}

/// 设置里的提供方 -> 网页翻译接口；非 Google / Bing 调用这里属于配置错误。
pub fn translate(provider: Provider, text: &str, target_code: &str) -> Result<String, String> {
    match provider {
        Provider::Google => translate_google(text, target_code),
        Provider::Bing => translate_bing(text, target_code),
        Provider::Telegram | Provider::Ai => Err("该提供方不走网页翻译接口".to_string()),
    }
}

/// 百分号编码：查询串用，保留 RFC 3986 非保留字符。
fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len().saturating_mul(3));
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

/// Google 接口目标语言码：TDLib / 设置目录的 12 项可直接使用。
fn google_target(target_code: &str) -> &str {
    match target_code {
        "zh-CN" | "zh-TW" | "en" | "ja" | "ru" | "es" | "de" | "fr" | "ko" | "it" | "pt" | "ar" => {
            target_code
        }
        _ => "zh-CN",
    }
}

/// 微软接口目标语言码：简繁中文使用 zh-Hans / zh-Hant，其余 10 项相同。
fn bing_target(target_code: &str) -> &str {
    match target_code {
        "zh-CN" => "zh-Hans",
        "zh-TW" => "zh-Hant",
        "en" | "ja" | "ru" | "es" | "de" | "fr" | "ko" | "it" | "pt" | "ar" => target_code,
        _ => "zh-Hans",
    }
}

fn get_text(url: &str, timeout: Duration) -> Result<String, String> {
    let request = agent().get(url).timeout(timeout);
    match request.call() {
        Ok(response) => response
            .into_string()
            .map_err(|error| format!("读取响应失败: {error}")),
        Err(ureq::Error::Status(status, response)) => {
            let body = response.into_string().unwrap_or_default();
            let snippet: String = body.chars().take(160).collect();
            Err(format!("HTTP {status}: {snippet}"))
        }
        Err(error) => Err(format!("网络错误: {error}")),
    }
}

fn translate_google(text: &str, target_code: &str) -> Result<String, String> {
    let target = google_target(target_code);
    let query = encode_component(text);
    let primary_url = format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={target}&dt=t&q={query}"
    );
    let primary =
        get_text(&primary_url, GOOGLE_PRIMARY_TIMEOUT).and_then(|body| parse_google(&body));
    match primary {
        Ok(text) => Ok(text),
        Err(primary_error) => {
            let fallback_url = format!(
                "https://clients5.google.com/translate_a/t?client=dict-chrome-ex&sl=auto&tl={target}&q={query}"
            );
            get_text(&fallback_url, REQUEST_TIMEOUT)
                .and_then(|body| parse_google(&body))
                .map_err(|fallback_error| {
                    format!("Google 翻译失败: {primary_error}; 备用接口: {fallback_error}")
                })
        }
    }
}

/// 解析 Google 两种响应：标准 `[[["译文",...],...]]` 与 clients5 `[["译文","源语言"]]`。
fn parse_google(body: &str) -> Result<String, String> {
    let value: Value =
        serde_json::from_str(body).map_err(|error| format!("响应不是合法 JSON: {error}"))?;
    let segments = value
        .get(0)
        .and_then(Value::as_array)
        .ok_or_else(|| "响应缺少译文数组".to_string())?;
    let mut out = String::new();
    for segment in segments {
        if let Some(text) = segment.as_str() {
            // clients5：第一个元素就是整段译文，第二个元素是检测到的源语言。
            out.push_str(text);
            break;
        }
        if let Some(text) = segment.get(0).and_then(Value::as_str) {
            out.push_str(text);
        }
    }
    Ok(out.trim().to_string())
}

fn translate_bing(text: &str, target_code: &str) -> Result<String, String> {
    let target = bing_target(target_code);
    let url = format!(
        "https://edge.microsoft.com/translate/translatetext?from=&to={target}&isEnterpriseClient=false"
    );
    let payload =
        serde_json::to_string(&[text]).map_err(|error| format!("请求序列化失败: {error}"))?;
    let response = agent()
        .post(&url)
        .set("Content-Type", "application/json")
        .set("Accept", "*/*")
        .set("Origin", "https://www.bing.com")
        .set("Referer", "https://www.bing.com/")
        .timeout(REQUEST_TIMEOUT)
        .send_string(&payload);
    let body = match response {
        Ok(response) => response
            .into_string()
            .map_err(|error| format!("Bing 读取响应失败: {error}"))?,
        Err(ureq::Error::Status(status, response)) => {
            let body = response.into_string().unwrap_or_default();
            let snippet: String = body.chars().take(160).collect();
            return Err(format!("Bing 翻译 HTTP {status}: {snippet}"));
        }
        Err(error) => return Err(format!("Bing 翻译网络错误: {error}")),
    };
    parse_bing(&body)
}

/// 解析微软返回：顶层是数组，每项 `{ translations: [{ text, to }] }`；单条翻译取第一项。
fn parse_bing(body: &str) -> Result<String, String> {
    let value: Value =
        serde_json::from_str(body).map_err(|error| format!("Bing 响应不是合法 JSON: {error}"))?;
    let first = value.get(0).unwrap_or(&value);
    let text = first
        .get("translations")
        .and_then(Value::as_array)
        .and_then(|translations| translations.first())
        .and_then(|translation| translation.get("text"))
        .and_then(Value::as_str)
        .or_else(|| first.as_str())
        .ok_or_else(|| {
            let snippet: String = body.chars().take(160).collect();
            format!("Bing 响应缺少译文: {snippet}")
        })?;
    Ok(text.trim().to_string())
}
