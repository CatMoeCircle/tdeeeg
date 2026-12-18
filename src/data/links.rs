//! Telegram 内部链接（t.me / tg://）的识别、规范化与兜底扫描。
//!
//! - host 取最后两段（`www.t.me` → `t.me`），scheme 是 http(s) 才算内部链接；
//! - `tg:` 协议也算内部链接；
//! - 真正的链接类型解析统一交给 TDLib `getInternalLinkType`，
//!   客户端只按返回的 `internalLinkType*`
//!   分派跳转动作。本模块不发请求，只负责「识别 + 规范化 + 无实体时的兜底扫描」。
//!
//! 为什么解析不在这里手写：tg:// 的形态非常多（resolve / join / user / proxy /
//! socks / boost / stickerset / theme / language / settings / msg_url …）
//! 也是全部交给 TDLib 判定；手写语法表会与 TDLib 的版本演进脱节。

/// 视为 Telegram 内部站点的 host（去掉
/// `telegra.ph`：本项目没有 Instant View，telegra.ph 文章按普通外链交给系统浏览器）。
pub const TELEGRAM_HOSTS: [&str; 4] = ["t.me", "telegram.me", "telegram.dog", "telegram.org"];

/// 把用户点到的文本规范成 TDLib `getInternalLinkType` 能接受的 URL。
///
/// - 去掉首尾空白；含控制字符的文本直接拒绝（不打开）；
/// - `t.me/xxx` / `www.telegram.me/xxx` 这类裸域名补 `https://`；
/// - `tg:resolve?…`（没有 `//`）补成 `tg://resolve?…`；
/// - 其它（含普通 http(s) 外链）原样返回，由调用方再按 [is_telegram_link] 分流。
pub fn normalize(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("tg://") {
        return Some(trimmed.to_owned());
    }
    if lower.starts_with("tg:") {
        // 少数客户端会把 tg:// 写成 tg:resolve?…，TDLib 只接受带 // 的形态。
        return Some(format!("tg://{}", &trimmed[3..]));
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(trimmed.to_owned());
    }
    if host_is_telegram(host_of(trimmed)) {
        return Some(format!("https://{trimmed}"));
    }
    None
}

/// 是否是 Telegram 内部链接（t.me / telegram.me / telegram.dog / tg://）。
///
/// 同口径：普通外链返回 false
/// 由调用方走系统浏览器。
pub fn is_telegram_link(raw: &str) -> bool {
    let Some(url) = normalize(raw) else {
        return false;
    };
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("tg://") {
        return true;
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return host_is_telegram(host_of(&url));
    }
    false
}

/// 从 URL 里取 host（去 scheme / userinfo / 端口，保留原样大小写）。
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    authority.split(':').next().unwrap_or(authority)
}

/// host 的最后两段是否命中 Telegram 域名（`www.t.me` / `t.me` 都算）。
fn host_is_telegram(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    let mut parts = host.rsplit('.');
    let (Some(tld), Some(domain)) = (parts.next(), parts.next()) else {
        return false;
    };
    let main = format!("{domain}.{tld}");
    TELEGRAM_HOSTS.contains(&main.as_str())
}

/// 纯文本兜底扫描出来的一个链接（字节区间，必然落在 char 边界上）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedLink {
    pub start: usize,
    pub end: usize,
    /// 点击目标：URL 原样；邮箱补 `mailto:`。
    pub target: String,
}

/// 没有 TDLib formattedText.entities 时的链接扫描（资料页简介 / 频道描述兜底）。
///
/// 规则：按空白切 token，剥掉首尾标点，
/// 识别 http(s) / tg:// / www. / 裸域名 / 邮箱。不引第三方 URL 库。
pub fn scan_links(text: &str) -> Vec<ScannedLink> {
    let mut spans = Vec::new();
    let mut token_start: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        if ch.is_whitespace() {
            if let Some(start) = token_start.take() {
                push_link_token(&mut spans, text, start, idx);
            }
        } else if token_start.is_none() {
            token_start = Some(idx);
        }
    }
    if let Some(start) = token_start {
        push_link_token(&mut spans, text, start, text.len());
    }
    spans
}

/// 判定单个 token 是否是链接 / 邮箱，是则记下去掉标点后的区间。
fn push_link_token(spans: &mut Vec<ScannedLink>, text: &str, start: usize, end: usize) {
    let token = &text[start..end];

    // 首部标点（引号 / 左括号）：ASCII 单字节与常见中文标点，按 char 边界推进。
    let mut lead = 0usize;
    for (idx, ch) in token.char_indices() {
        if matches!(
            ch,
            '"' | '\'' | '(' | '[' | '{' | '<' | '“' | '‘' | '「' | '『' | '《' | '（' | '【'
        ) {
            lead = idx + ch.len_utf8();
        } else {
            break;
        }
    }

    // 尾部标点（句号 / 逗号 / 右括号等）：保留合法 URL 结尾字符。
    let mut trail = token.len();
    for (idx, ch) in token.char_indices().rev() {
        if matches!(
            ch,
            '"' | '\''
                | ')'
                | ']'
                | '}'
                | '>'
                | '.'
                | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '。'
                | '，'
                | '、'
                | '；'
                | '：'
                | '！'
                | '？'
                | '）'
                | '】'
                | '」'
                | '』'
                | '》'
                | '”'
                | '’'
                | '…'
        ) {
            trail = idx;
        } else {
            break;
        }
    }

    if lead >= trail {
        return;
    }
    let core = &token[lead..trail];
    let Some(target) = link_target(core) else {
        return;
    };
    spans.push(ScannedLink {
        start: start + lead,
        end: start + trail,
        target,
    });
}

/// token → 点击目标；不是链接返回 None。
fn link_target(token: &str) -> Option<String> {
    let lower = token.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("tg://")
        || lower.starts_with("www.")
    {
        return Some(token.to_owned());
    }
    if token.contains('@') {
        return looks_like_email(token).then(|| format!("mailto:{token}"));
    }
    looks_like_bare_domain(token).then(|| token.to_owned())
}

fn looks_like_email(token: &str) -> bool {
    let Some((local, domain)) = token.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.contains('@') {
        return false;
    }
    if !local
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c))
    {
        return false;
    }
    let Some((_, tld)) = domain.rsplit_once('.') else {
        return false;
    };
    tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

/// 裸域名（如 t.me/xxx、github.com）：只看第一个路径段，要求有「点 + 字母顶级域」。
fn looks_like_bare_domain(token: &str) -> bool {
    let host = token.split(['/', '?', '#']).next().unwrap_or_default();
    if host.is_empty() || host.starts_with('.') || !host.contains('.') {
        return false;
    }
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return false;
    }
    let Some((_, tld)) = host.rsplit_once('.') else {
        return false;
    };
    tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(text: &str) -> Vec<&str> {
        scan_links(text)
            .into_iter()
            .map(|span| &text[span.start..span.end])
            .collect()
    }

    #[test]
    fn detects_telegram_hosts_and_scheme() {
        for url in [
            "https://t.me/durov",
            "http://t.me/durov",
            "https://www.t.me/durov",
            "t.me/durov",
            "www.telegram.me/durov",
            "https://telegram.dog/durov",
            "telegram.org/faq",
            "tg://resolve?domain=durov",
            "tg:resolve?domain=durov",
        ] {
            assert!(is_telegram_link(url), "{url} 应识别为内部链接");
        }
        for url in [
            "https://example.com/durov",
            "https://telegra.ph/title-01-01",
            "https://notme.io/x",
            "javascript:alert(1)",
            "mailto:a@b.com",
            "",
        ] {
            assert!(!is_telegram_link(url), "{url} 不应识别为内部链接");
        }
    }

    #[test]
    fn normalizes_bare_and_scheme_variants() {
        assert_eq!(
            normalize("t.me/durov").as_deref(),
            Some("https://t.me/durov")
        );
        assert_eq!(
            normalize("  https://t.me/durov  ").as_deref(),
            Some("https://t.me/durov")
        );
        assert_eq!(
            normalize("tg:resolve?domain=durov").as_deref(),
            Some("tg://resolve?domain=durov")
        );
        assert_eq!(
            normalize("https://example.com").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(normalize("a\u{0000}b"), None);
        assert_eq!(normalize("   "), None);
    }

    #[test]
    fn host_matches_last_two_labels_only() {
        assert!(is_telegram_link("https://a.b.t.me/durov"));
        assert!(!is_telegram_link("https://t.me.evil.com/durov"));
        assert!(!is_telegram_link("https://evilt.me/durov"));
    }

    #[test]
    fn scans_links_and_emails() {
        assert_eq!(
            spans("看这个 https://example.com/a?b=1 谢谢"),
            vec!["https://example.com/a?b=1"]
        );
        assert_eq!(
            spans("联系 foo.bar+baz@mail.example.com。"),
            vec!["foo.bar+baz@mail.example.com"]
        );
        assert_eq!(spans("（https://t.me/abc）"), vec!["https://t.me/abc"]);
        assert_eq!(spans("\"www.example.com\","), vec!["www.example.com"]);
        assert_eq!(
            spans("见 github.com/tdeeeg 仓库"),
            vec!["github.com/tdeeeg"]
        );
        assert!(spans("没有链接，只有标点。").is_empty());
    }

    #[test]
    fn scanned_email_target_gets_mailto() {
        let found = scan_links("mail me: a@b.com");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].target, "mailto:a@b.com");
    }
}
