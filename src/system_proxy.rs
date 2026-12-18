//! 读取系统代理（登录设置 -> 代理 -> 跟随系统 / 始终使用系统）。

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemProxy {
    pub host: String,
    pub port: u16,
}

impl SystemProxy {
    pub fn label(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

pub fn current() -> Option<SystemProxy> {
    #[cfg(windows)]
    {
        current_windows()
    }
    #[cfg(not(windows))]
    {
        current_env()
    }
}

#[cfg(windows)]
fn current_windows() -> Option<SystemProxy> {
    use std::ffi::c_void;
    use windows::core::w;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    };

    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");

    let mut enabled = 0_u32;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    let mut kind = REG_DWORD;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("ProxyEnable"),
            RRF_RT_REG_DWORD,
            Some(&mut kind),
            Some(&mut enabled as *mut _ as *mut c_void),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS || enabled == 0 {
        return None;
    }

    let mut buffer = [0_u16; 2048];
    let mut bytes = (buffer.len() * 2) as u32;
    let mut kind = REG_SZ;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("ProxyServer"),
            RRF_RT_REG_SZ,
            Some(&mut kind),
            Some(buffer.as_mut_ptr() as *mut c_void),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = (bytes as usize / 2).saturating_sub(1).min(buffer.len());
    let raw = String::from_utf16_lossy(&buffer[..len]);
    parse_proxy_server(&raw)
}

#[cfg(not(windows))]
fn current_env() -> Option<SystemProxy> {
    for key in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
        if let Ok(value) = std::env::var(key) {
            if let Some(proxy) = parse_proxy_server(&value) {
                return Some(proxy);
            }
        }
    }
    None
}

fn parse_proxy_server(raw: &str) -> Option<SystemProxy> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let selected = raw
        .split(';')
        .find_map(|part| {
            let part = part.trim();
            let (scheme, value) = part.split_once('=')?;
            matches!(
                scheme.trim().to_ascii_lowercase().as_str(),
                "http" | "https"
            )
            .then_some(value.trim())
        })
        .unwrap_or(raw);
    let selected = selected
        .trim()
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_start_matches("socks5://");
    let (host, port) = selected.rsplit_once(':')?;
    let host = host.trim().trim_matches(['[', ']']);
    if host.is_empty() {
        return None;
    }
    let port = port.trim().parse::<u16>().ok().filter(|p| *p > 0)?;
    Some(SystemProxy {
        host: host.to_owned(),
        port,
    })
}

#[cfg(test)]
mod tests {
    use super::parse_proxy_server;

    #[test]
    fn parses_plain_and_per_scheme_proxy() {
        assert_eq!(parse_proxy_server("127.0.0.1:7890").unwrap().port, 7890);
        let proxy = parse_proxy_server("http=10.0.0.8:8080;https=10.0.0.8:8443").unwrap();
        assert_eq!((proxy.host.as_str(), proxy.port), ("10.0.0.8", 8080));
        assert!(parse_proxy_server("").is_none());
    }
}
