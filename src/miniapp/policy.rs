//! Mini App URL / origin 安全策略。
//!
//! Mini App 是第三方页面：URL 由 TDLib 下发，但页面里的跳转、web_app_open_link
//! 都来自不可信 JS。原生宿主必须在加载前和每次导航前做独立校验，不能把 WebView
//! 当沙箱用，需要完整 origin 策略。
//!
//! 规则（Mini App 安全边界）：
//! - 启动 URL 只接受 https://、公网域名、默认端口 443，拒绝凭证、IP 字面量、
//!   回环/内网/链路本地地址、非 ASCII 域名（要求 punycode）、单标签主机名；
//! - 导航：同源（scheme+host+port）放行；其它 https 公网地址交给系统浏览器
//!   （先由用户确认，Navigation::External）；非 https、带凭证、私有地址、
//!   Telegram 内部域名（t.me / telegram.me / telegram.dog / tg.dev）一律拦截，
//!   内部链接由客户端自己的链接路由处理，绝不允许第三方页面借 WebView 跳回
//!   内部协议。
//!
//! web_app_open_tg_link 的目标本来就是 t.me（在这里会被判成 TelegramHost 拦下），
//! 所以它不走导航分类：lifecycle 把页面的 path_full 拼成 `https://t.me…` 后走
//! Effect::OpenExternal（先确认再打开），页面给出的内容改不了 host。
//!
//! 本模块把「能加载什么」和「什么时候交给系统」拆成显式枚举，便于测试与审计。

use std::fmt;

/// 启动 URL 的最大长度（超过视为畸形 / 攻击载荷）。
///
/// 2048 不够：TDLib 下发的 Mini App URL 把 `tgWebAppData`（query_id + 转义过的
/// user JSON + auth_date + hash）放在 fragment 里，真实样本普遍 700–1500 字节，
/// 加路径与 query 后很容易越过 2048。放宽到 8192，仍然拦得住畸形超长输入。
pub const MAX_URL_LEN: usize = 8192;
/// https 默认端口。
pub const HTTPS_PORT: u16 = 443;

/// Mini App 的 origin（scheme 恒为 https，所以只存 host + port）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Origin {
    pub host: String,
    pub port: u16,
}

impl Origin {
    /// 严格同源比较（host 已规范化：小写、去尾点、punycode）。
    pub fn same_origin(&self, other: &Self) -> bool {
        self.host == other.host && self.port == other.port
    }
}

/// 通过安全策略的 Mini App 启动 URL。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiniAppUrl {
    /// 规范化 host（小写 ASCII / punycode，无尾点）。
    pub host: String,
    pub port: u16,
    /// 路径 + query（不含 fragment），始终以 / 开头。
    pub path: String,
    /// fragment（不含 `#`；None = 没有）。
    ///
    /// Telegram Mini App 的 initData 就放在这里（`#tgWebAppData=query_id%3D…`），
    /// 页面里的 telegram-web-app.js 从 `location.hash` 读它。**不能丢**：丢掉后页面
    /// 没有任何用户身份，BotFather 这类 app 会直接渲染「Session expired」。
    /// fragment 不参与 authority / origin 判断，也不发给服务器，不会放宽安全策略。
    pub fragment: Option<String>,
}

impl MiniAppUrl {
    /// 按启动策略解析 URL；任何不合规都返回具体原因。
    pub fn parse(raw: &str) -> Result<Self, UrlError> {
        parse_launch(raw)
    }

    pub fn origin(&self) -> Origin {
        Origin {
            host: self.host.clone(),
            port: self.port,
        }
    }

    /// 规范化后的可加载 URL。
    ///
    /// **fragment 必须原样带回**（Mini App 的 initData 是 `#tgWebAppData=…`）：
    /// 丢掉后页面一加载就「Session expired」。
    pub fn as_string(&self) -> String {
        let base = if self.port == HTTPS_PORT {
            format!("https://{}{}", self.host, self.path)
        } else {
            format!("https://{}:{}{}", self.host, self.port, self.path)
        };
        match &self.fragment {
            Some(fragment) => format!("{base}#{fragment}"),
            None => base,
        }
    }
}

/// 启动 URL 被拒绝的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlError {
    Empty,
    TooLong,
    BadCharacters,
    BadScheme,
    MissingHost,
    UserInfo,
    NonAsciiHost,
    IpLiteral,
    PrivateHost,
    TelegramHost,
    BadPort,
    BadHost,
}

impl UrlError {
    /// 面向用户的失败原因（toast / 日志）。
    pub fn reason_zh(self) -> &'static str {
        match self {
            UrlError::Empty => "Mini App 地址为空",
            UrlError::TooLong => "Mini App 地址过长",
            UrlError::BadCharacters => "Mini App 地址包含非法字符",
            UrlError::BadScheme => "Mini App 只允许 https 地址",
            UrlError::MissingHost => "Mini App 地址缺少域名",
            UrlError::UserInfo => "Mini App 地址不允许携带账号凭证",
            UrlError::NonAsciiHost => "Mini App 域名必须是 punycode（不允许非 ASCII 字符）",
            UrlError::IpLiteral => "Mini App 不允许使用 IP 地址",
            UrlError::PrivateHost => "Mini App 不允许访问本机 / 内网地址",
            UrlError::TelegramHost => "Telegram 内部链接不能作为 Mini App 页面加载",
            UrlError::BadPort => "Mini App 只允许 https 默认端口",
            UrlError::BadHost => "Mini App 域名格式无效",
        }
    }
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason_zh())
    }
}

/// 页面导航的去向。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Navigation {
    /// 同源 https：留在 WebView 内加载。
    Allow,
    /// 外部 https 公网地址：先向用户确认，再用系统浏览器打开（不在 WebView 内）。
    External { url: String },
    /// 拦截：非 https / 凭证 / 私有地址 / Telegram 内部域名 / 畸形地址。
    Block(NavBlock),
}

/// 导航被拦截的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavBlock {
    Malformed,
    UnsafeScheme,
    UserInfo,
    PrivateHost,
    TelegramHost,
    BadHost,
}

impl NavBlock {
    pub fn reason_zh(self) -> &'static str {
        match self {
            NavBlock::Malformed => "链接格式无效",
            NavBlock::UnsafeScheme => "只允许 https 链接",
            NavBlock::UserInfo => "链接不允许携带账号凭证",
            NavBlock::PrivateHost => "链接指向本机 / 内网地址",
            NavBlock::TelegramHost => "Telegram 内部链接由客户端处理",
            NavBlock::BadHost => "链接域名无效",
        }
    }
}

/// 启动 URL 校验：https:// + 公网域名 + 端口 443。
fn parse_launch(raw: &str) -> Result<MiniAppUrl, UrlError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(UrlError::Empty);
    }
    if raw.len() > MAX_URL_LEN {
        return Err(UrlError::TooLong);
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(UrlError::BadCharacters);
    }
    let (scheme, rest) = raw.split_once("://").ok_or(UrlError::BadScheme)?;
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(UrlError::BadScheme);
    }
    // fragment 保留：Mini App 的 initData 在 `#tgWebAppData=…`，但 authority / origin
    // 只从 `#` 之前的部分取（fragment 改不了 origin）。
    let (rest, fragment) = match rest.split_once('#') {
        Some((head, fragment)) => (head, (!fragment.is_empty()).then(|| fragment.to_owned())),
        None => (rest, None),
    };
    let (authority, path) = split_authority(rest);
    if authority.is_empty() {
        return Err(UrlError::MissingHost);
    }
    let (host, port) = parse_authority(authority)?;
    if port != HTTPS_PORT {
        return Err(UrlError::BadPort);
    }
    validate_launch_host(&host)?;
    Ok(MiniAppUrl {
        host,
        port,
        path: normalize_path(path)?,
        fragment,
    })
}

/// 按 scheme 切出 authority 与 path（path 含 ?query）。
fn split_authority(rest: &str) -> (&str, &str) {
    match rest.find(|c| c == '/' || c == '?') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    }
}

/// 解析 host[:port]，host 只做字符级规范化，不做公网校验。
fn parse_authority(authority: &str) -> Result<(String, u16), UrlError> {
    if authority.contains('@') {
        return Err(UrlError::UserInfo);
    }
    if authority.contains('[') || authority.contains(']') {
        // IPv6 字面量：Mini App 一律不允许（也避免 [::1] 之类绕过内网检查）。
        return Err(UrlError::IpLiteral);
    }
    let (host_raw, port) = match authority.rsplit_once(':') {
        Some((host, port)) => {
            if host.contains(':') {
                return Err(UrlError::BadHost);
            }
            if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
                return Err(UrlError::BadPort);
            }
            let port = port.parse::<u16>().map_err(|_| UrlError::BadPort)?;
            (host, Some(port))
        }
        None => (authority, None),
    };
    if host_raw.is_empty() {
        return Err(UrlError::MissingHost);
    }
    if !host_raw.is_ascii() {
        return Err(UrlError::NonAsciiHost);
    }
    let host = host_raw.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return Err(UrlError::BadHost);
    }
    Ok((host, port.unwrap_or(HTTPS_PORT)))
}

/// 启动 URL 的 host 必须是一个公网域名。
fn validate_launch_host(host: &str) -> Result<(), UrlError> {
    if is_ip_literal(host) {
        return Err(UrlError::IpLiteral);
    }
    if is_telegram_internal_host(host) {
        return Err(UrlError::TelegramHost);
    }
    if is_private_host(host) {
        return Err(UrlError::PrivateHost);
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        // 单标签主机名（localhost / intranet）没有公网含义。
        return Err(UrlError::BadHost);
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return Err(UrlError::BadHost);
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(UrlError::BadHost);
        }
        if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(UrlError::BadHost);
        }
    }
    // 顶级标签必须是字母组成的 TLD（拒绝 127.0.0.1 / 192.168.0.1 之类漏网）。
    let tld = labels.last().copied().unwrap_or("");
    if tld.len() < 2 || !tld.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err(UrlError::BadHost);
    }
    Ok(())
}

/// 规范化 path：空 → /，?query → /?query，拒绝反斜杠与控制字符。
fn normalize_path(path: &str) -> Result<String, UrlError> {
    if path.chars().any(|c| c.is_control() || c == '\\') {
        return Err(UrlError::BadCharacters);
    }
    if path.is_empty() {
        return Ok("/".to_owned());
    }
    if path.starts_with('/') {
        Ok(path.to_owned())
    } else {
        Ok(format!("/{path}"))
    }
}

/// 判断 host 是否为 IP 字面量（v4/v6 标准写法）。
pub fn is_ip_literal(host: &str) -> bool {
    let h = host.trim_matches(['[', ']']).trim_end_matches('.');
    h.parse::<std::net::IpAddr>().is_ok()
        || h.rsplit_once('.')
            .map(|(_, last)| {
                last.chars().all(|c| c.is_ascii_digit())
                    && h.chars().all(|c| c.is_ascii_digit() || c == '.')
            })
            .unwrap_or(false)
}

/// 判断 host 是否指向本机 / 内网 / 保留地址。
pub fn is_private_host(host: &str) -> bool {
    let h = host
        .trim_end_matches('.')
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    if h == "localhost"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
        || h.ends_with(".localdomain")
        || h.ends_with(".home.arpa")
        || h.ends_with(".lan")
    {
        return true;
    }
    match h.parse::<std::net::IpAddr>() {
        Ok(ip) => ip_is_private(ip),
        Err(_) => false,
    }
}

fn ip_is_private(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_unspecified()
                || v4.is_private()
                || o[0] == 0
                || (o[0] == 169 && o[1] == 254)
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                || o[0] >= 224
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() || v6.is_unspecified() || v6.is_unique_local() {
                return true;
            }
            if v6.is_unicast_link_local() {
                return true;
            }
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ip_is_private(IpAddr::V4(v4));
            }
            false
        }
    }
}

/// Telegram 内部域名：必须交给客户端链接路由，不能作为页面加载或 WebView 导航目的地。
pub fn is_telegram_internal_host(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    const INTERNAL: [&str; 4] = ["t.me", "telegram.me", "telegram.dog", "tg.dev"];
    INTERNAL
        .iter()
        .any(|domain| h == *domain || h.ends_with(&format!(".{domain}")))
}

/// 解析页面运行期导航目标，决定放行 / 外部打开 / 拦截。
///
/// app 是当前 Mini App 的 origin：只有同源才允许留在 WebView 里，
/// 其它公网 https 地址一律经用户确认后交给系统浏览器。
pub fn classify_navigation(app: &Origin, target: &str) -> Navigation {
    let t = target.trim();
    if t.is_empty() || t.len() > MAX_URL_LEN {
        return Navigation::Block(NavBlock::Malformed);
    }
    if t.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Navigation::Block(NavBlock::Malformed);
    }
    let (scheme, rest) = match t.split_once("://") {
        Some(parts) => parts,
        None => return Navigation::Block(NavBlock::UnsafeScheme),
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return Navigation::Block(NavBlock::UnsafeScheme);
    }
    let rest = rest.split('#').next().unwrap_or("");
    let (authority, path) = split_authority(rest);
    if authority.is_empty() {
        return Navigation::Block(NavBlock::Malformed);
    }
    if authority.contains('@') {
        return Navigation::Block(NavBlock::UserInfo);
    }
    // 导航允许非 443 端口（某些 app 会跳自己的 8443 等），但 origin 比较必须带上端口。
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => {
            if host.contains(':') {
                return Navigation::Block(NavBlock::Malformed);
            }
            if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
                return Navigation::Block(NavBlock::Malformed);
            }
            match port.parse::<u16>() {
                Ok(port) if port > 0 => (host, port),
                _ => return Navigation::Block(NavBlock::Malformed),
            }
        }
        None => (authority, HTTPS_PORT),
    };
    if host.is_empty() || !host.is_ascii() {
        return Navigation::Block(NavBlock::Malformed);
    }
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return Navigation::Block(NavBlock::Malformed);
    }
    if is_telegram_internal_host(&host) {
        return Navigation::Block(NavBlock::TelegramHost);
    }
    if is_private_host(&host) || is_ip_literal(&host) {
        return Navigation::Block(NavBlock::PrivateHost);
    }
    if host.split('.').any(|label| {
        label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-')
    }) {
        return Navigation::Block(NavBlock::BadHost);
    }
    let origin = Origin { host, port };
    if origin.same_origin(app) {
        return Navigation::Allow;
    }
    let path = match normalize_path(path) {
        Ok(path) => path,
        Err(_) => return Navigation::Block(NavBlock::Malformed),
    };
    let url = if port == HTTPS_PORT {
        format!("https://{}{}", origin.host, path)
    } else {
        format!("https://{}:{}{}", origin.host, port, path)
    };
    Navigation::External { url }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_public_https_urls() {
        let cases = [
            ("https://example.com", "example.com", "/"),
            ("https://example.com/", "example.com", "/"),
            (
                "https://example.com/app?x=1#frag",
                "example.com",
                "/app?x=1",
            ),
            ("HTTPS://Example.COM/A", "example.com", "/A"),
            ("https://example.com:443/a", "example.com", "/a"),
            ("https://example.com./a", "example.com", "/a"),
            (
                "https://xn--bcher-kva.example/a",
                "xn--bcher-kva.example",
                "/a",
            ),
            (
                "https://example.com?tgWebAppStartParam=1",
                "example.com",
                "/?tgWebAppStartParam=1",
            ),
        ];
        for (raw, host, path) in cases {
            let url = MiniAppUrl::parse(raw)
                .unwrap_or_else(|e| panic!("{raw} 应通过: {}", e.reason_zh()));
            assert_eq!(url.host, host, "raw={raw}");
            assert_eq!(url.port, 443, "raw={raw}");
            assert_eq!(url.path, path, "raw={raw}");
        }
        assert_eq!(
            MiniAppUrl::parse("https://example.com/a").unwrap().origin(),
            Origin {
                host: "example.com".into(),
                port: 443
            }
        );
        assert_eq!(
            MiniAppUrl::parse("https://example.com")
                .unwrap()
                .as_string(),
            "https://example.com/"
        );
    }

    #[test]
    fn keeps_init_data_fragment() {
        // Telegram 把 initData 放在 fragment 里（#tgWebAppData=…），页面从 location.hash
        // 读；丢了这个 fragment，BotFather 这类 app 会直接显示 Session expired。
        let url = MiniAppUrl::parse(
            "https://example.com/app?x=1#tgWebAppData=query_id%3DAAA%26user%3D%7B%7D&tgWebAppVersion=7.0",
        )
        .expect("带 initData fragment 的 URL 应通过");
        assert_eq!(url.path, "/app?x=1");
        assert_eq!(
            url.fragment.as_deref(),
            Some("tgWebAppData=query_id%3DAAA%26user%3D%7B%7D&tgWebAppVersion=7.0")
        );
        assert_eq!(
            url.as_string(),
            "https://example.com/app?x=1#tgWebAppData=query_id%3DAAA%26user%3D%7B%7D&tgWebAppVersion=7.0"
        );
        // 纯 fragment（没有 query）同样保留；空 fragment 视为没有。
        assert_eq!(
            MiniAppUrl::parse("https://example.com/#tgWebAppData=hash")
                .unwrap()
                .as_string(),
            "https://example.com/#tgWebAppData=hash"
        );
        assert_eq!(
            MiniAppUrl::parse("https://example.com/#")
                .unwrap()
                .as_string(),
            "https://example.com/"
        );
        // origin 只看 fragment 之前的部分。
        assert_eq!(
            MiniAppUrl::parse("https://example.com/a#https://evil.com")
                .unwrap()
                .origin()
                .host,
            "example.com"
        );
    }

    #[test]
    fn rejects_unsafe_launch_urls() {
        let cases: [(&str, UrlError); 24] = [
            ("", UrlError::Empty),
            ("   ", UrlError::Empty),
            ("http://example.com", UrlError::BadScheme),
            ("javascript:alert(1)", UrlError::BadScheme),
            ("data:text/html,<b>x</b>", UrlError::BadScheme),
            ("file:///C:/Windows/System32/calc.exe", UrlError::BadScheme),
            ("blob:https://example.com/uuid", UrlError::BadScheme),
            ("tg://resolve?domain=bot", UrlError::BadScheme),
            ("https:///path", UrlError::MissingHost),
            ("https://", UrlError::MissingHost),
            ("https://user:pass@example.com", UrlError::UserInfo),
            ("https://t.me/bot", UrlError::TelegramHost),
            ("https://telegram.me/bot", UrlError::TelegramHost),
            ("https://sub.t.me/x", UrlError::TelegramHost),
            ("https://127.0.0.1/", UrlError::IpLiteral),
            ("https://192.168.0.1/", UrlError::IpLiteral),
            ("https://[::1]/", UrlError::IpLiteral),
            ("https://localhost/", UrlError::PrivateHost),
            ("https://app.localhost/", UrlError::PrivateHost),
            ("https://printer.local/", UrlError::PrivateHost),
            ("https://metadata.internal/", UrlError::PrivateHost),
            ("https://example.com:8443/", UrlError::BadPort),
            ("https://example.com:0/", UrlError::BadPort),
            ("https://bücher.example/", UrlError::NonAsciiHost),
        ];
        for (raw, expected) in cases {
            let got = MiniAppUrl::parse(raw).unwrap_err();
            assert_eq!(got, expected, "raw={raw}");
        }
        assert_eq!(
            MiniAppUrl::parse("https://intranet/").unwrap_err(),
            UrlError::BadHost
        );
        assert_eq!(
            MiniAppUrl::parse("https://exa mple.com/").unwrap_err(),
            UrlError::BadCharacters
        );
        assert_eq!(
            MiniAppUrl::parse("https://example..com/").unwrap_err(),
            UrlError::BadHost
        );
        assert_eq!(
            MiniAppUrl::parse("https://-bad.example/").unwrap_err(),
            UrlError::BadHost
        );
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL_LEN));
        assert_eq!(MiniAppUrl::parse(&long).unwrap_err(), UrlError::TooLong);
    }

    #[test]
    fn navigation_same_origin_allowed() {
        let app = Origin {
            host: "app.example".into(),
            port: 443,
        };
        for target in [
            "https://app.example/next",
            "https://app.example:443/next?x=1#frag",
            "https://APP.EXAMPLE/next",
        ] {
            assert_eq!(
                classify_navigation(&app, target),
                Navigation::Allow,
                "target={target}"
            );
        }
    }

    #[test]
    fn navigation_external_public_https() {
        let app = Origin {
            host: "app.example".into(),
            port: 443,
        };
        assert_eq!(
            classify_navigation(&app, "https://other.example/page?q=1"),
            Navigation::External {
                url: "https://other.example/page?q=1".into()
            }
        );
        assert_eq!(
            classify_navigation(&app, "https://other.example:8443/x"),
            Navigation::External {
                url: "https://other.example:8443/x".into()
            }
        );
        // 子域是不同 origin，走外部打开而不是留在 WebView。
        assert_eq!(
            classify_navigation(&app, "https://cdn.app.example/x"),
            Navigation::External {
                url: "https://cdn.app.example/x".into()
            }
        );
    }

    #[test]
    fn navigation_blocks_unsafe_targets() {
        let app = Origin {
            host: "app.example".into(),
            port: 443,
        };
        let cases: [(&str, NavBlock); 16] = [
            ("", NavBlock::Malformed),
            ("   ", NavBlock::Malformed),
            ("http://app.example/x", NavBlock::UnsafeScheme),
            ("http://evil.example/x", NavBlock::UnsafeScheme),
            ("javascript:alert(1)", NavBlock::UnsafeScheme),
            ("data:text/html,x", NavBlock::UnsafeScheme),
            ("file:///etc/passwd", NavBlock::UnsafeScheme),
            ("tg://resolve?domain=x", NavBlock::UnsafeScheme),
            ("mailto:a@b.c", NavBlock::UnsafeScheme),
            ("https://app.example@evil.example/", NavBlock::UserInfo),
            ("https://t.me/joinchat/x", NavBlock::TelegramHost),
            ("https://telegram.dog/x", NavBlock::TelegramHost),
            ("https://127.0.0.1/x", NavBlock::PrivateHost),
            ("https://[::1]/x", NavBlock::Malformed),
            ("https://localhost/x", NavBlock::PrivateHost),
            ("https://10.0.0.1/x", NavBlock::PrivateHost),
        ];
        for (target, expected) in cases {
            assert_eq!(
                classify_navigation(&app, target),
                Navigation::Block(expected),
                "target={target}"
            );
        }
        assert_eq!(
            classify_navigation(&app, "https:///x"),
            Navigation::Block(NavBlock::Malformed)
        );
        assert_eq!(
            classify_navigation(&app, "https://app.example:abc/x"),
            Navigation::Block(NavBlock::Malformed)
        );
    }

    #[test]
    fn private_host_detection_covers_special_ranges() {
        for host in [
            "localhost",
            "a.localhost",
            "x.local",
            "x.internal",
            "x.home.arpa",
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.1.1",
            "0.0.0.0",
            "100.64.0.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "fc00::1",
            "fe80::1",
        ] {
            assert!(is_private_host(host), "{host} 应视为私有/保留地址");
        }
        for host in [
            "example.com",
            "8.8.8.8",
            "172.32.0.1",
            "2001:4860:4860::8888",
        ] {
            assert!(!is_private_host(host), "{host} 不应视为私有地址");
        }
    }

    #[test]
    fn telegram_internal_hosts() {
        for host in [
            "t.me",
            "T.ME",
            "sub.t.me.",
            "telegram.me",
            "x.telegram.dog",
            "tg.dev",
        ] {
            assert!(is_telegram_internal_host(host), "{host}");
        }
        for host in ["notme.com", "telegra.ph", "example.com"] {
            assert!(!is_telegram_internal_host(host), "{host}");
        }
    }
}
