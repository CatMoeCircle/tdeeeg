//! 控制面错误类型（docs/multiprocess/02-ipc-protocol.md §10/§12）。
//!
//! 只放协议层自己能判定的错误；业务语义错误走 EVENT 消息的 code，不在这里。

use std::fmt;

/// 本 crate 统一的结果类型。
pub type Result<T> = std::result::Result<T, Error>;

/// tdeeeg-ipc 的结构化错误；帧层与消息层只返回错误，绝不 panic。
#[derive(Debug)]
pub enum Error {
    /// 底层 IO 失败（socket 读写、监听、spawn 等）。
    Io(std::io::Error),
    /// 单帧 payload 超过 16 MiB 上限。
    PayloadTooLarge { len: usize },
    /// 对端已关闭连接/通道（与 IO EOF 区分，便于调用方决定是否重启）。
    ConnectionClosed,
    /// 帧头 flags 非 0（首期保留位，必须为 0）。
    BadFlags(u16),
    /// 帧头 kind 不在 1..=14 的封闭集合。
    UnknownKind(u16),
    /// payload 编解码失败（长度不符、字段越界、postcard 失败等）。
    Decode(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "IPC IO 错误: {error}"),
            Self::PayloadTooLarge { len } => write!(f, "IPC payload 超长: {len} 字节（上限 16 MiB）"),
            Self::ConnectionClosed => write!(f, "IPC 连接已关闭"),
            Self::BadFlags(flags) => write!(f, "IPC 帧头 flags 非法: {flags}"),
            Self::UnknownKind(kind) => write!(f, "IPC 帧 kind 非法/未知: {kind}"),
            Self::Decode(message) => write!(f, "IPC payload 解码失败: {message}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_error_display_is_not_empty() {
        let error = Error::from(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "eof"));
        assert!(!error.to_string().is_empty());
        assert!(std::error::Error::source(&error).is_some());
    }
}
