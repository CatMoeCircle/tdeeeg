//! 12 字节帧头与整帧编解码（docs/multiprocess/02-ipc-protocol.md 第 4 节）。
//!
//! 每帧 = 12 字节头 + payload，全部小端：
//!
//! | offset | size | 类型 | 字段 |
//! |-------:|-----:|------|------|
//! | 0      | 4    | u32  | payload_len（不含头，上限 16 MiB） |
//! | 4      | 2    | u16  | kind（1..=14，见 message 消息表） |
//! | 6      | 2    | u16  | flags（必须为 0，保留位） |
//! | 8      | 4    | u32  | request_id（仅 REQUEST/RESPONSE 使用） |
//!
//! 帧头没有 magic 与协议版本：版本在 HELLO 握手里协商（见 message 模块）。
//! 解码失败一律返回结构化 Error，绝不 panic；payload_len 超过 16 MiB、未知
//! kind、flags 非 0 都按协议第 4 节规则 1-3 报"断链"错误，不做截断读取。
//! FrameReader 按两段读取：先读满 12 字节头，再读满 payload_len（协议规则 5）。

use std::io::{self, Read, Write};

use crate::error::Error;
/// 协议版本（本 crate 与 HELLO 握手共用的控制面版本号）。
pub use crate::message::PROTOCOL_VERSION;

/// 帧头字节数。12 字节是冻结的定长 ABI，不随消息类型变化。
pub const HEADER_LEN: usize = 12;

/// 单帧 payload 上限：16 MiB。超限即断链，不做截断读取。
pub const MAX_PAYLOAD: usize = 16 * 1024 * 1024;

/// 合法 kind 的下界（HELLO）。
pub const KIND_MIN: u16 = 1;

/// 合法 kind 的上界（FRAME_FORMAT）。
pub const KIND_MAX: u16 = 14;

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    let mut raw = [0u8; 2];
    raw.copy_from_slice(&bytes[offset..offset + 2]);
    u16::from_le_bytes(raw)
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    let mut raw = [0u8; 4];
    raw.copy_from_slice(&bytes[offset..offset + 4]);
    u32::from_le_bytes(raw)
}

fn kind_in_range(kind: u16) -> bool {
    (KIND_MIN..=KIND_MAX).contains(&kind)
}

/// 一帧控制面消息：帧头字段 + 不透明 payload 字节。
///
/// payload 对帧层是不透明的（REQUEST/UPDATE 里就是 TDLib 原始 JSON），帧层
/// 不解析、不改写。flags 是保留位，正常构造恒为 0。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// 消息类型，1..=14。
    pub kind: u16,
    /// 保留位；编码时必须是 0，解码时非 0 即报错。
    pub flags: u16,
    /// 帧头 request_id；无请求语义的帧填 0。
    pub request_id: u32,
    /// 原始 payload 字节，帧层不解析。
    pub payload: Vec<u8>,
}

impl Frame {
    /// 构造一帧并校验 kind 范围与 payload 上限；flags 固定为 0。
    pub fn new(kind: u16, request_id: u32, payload: Vec<u8>) -> Result<Frame, Error> {
        Self::with_flags(kind, 0, request_id, payload)
    }

    /// 构造无 payload 的控制帧（PING/PONG 等）。
    pub fn empty(kind: u16) -> Result<Frame, Error> {
        Frame::new(kind, 0, Vec::new())
    }

    /// 构造并校验 flags；只应在测试或将来扩展保留位时使用。
    pub fn with_flags(
        kind: u16,
        flags: u16,
        request_id: u32,
        payload: Vec<u8>,
    ) -> Result<Frame, Error> {
        if !kind_in_range(kind) {
            return Err(Error::UnknownKind(kind));
        }
        if payload.len() > MAX_PAYLOAD {
            return Err(Error::PayloadTooLarge {
                len: payload.len(),
            });
        }
        if flags != 0 {
            return Err(Error::BadFlags(flags));
        }
        Ok(Frame {
            kind,
            flags,
            request_id,
            payload,
        })
    }

    /// 整帧编码后的字节数（12 字节头 + payload）。
    pub fn encoded_len(&self) -> usize {
        HEADER_LEN + self.payload.len()
    }

    /// 编码成完整帧字节（12 字节头 + payload）。
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let mut out = Vec::with_capacity(self.encoded_len());
        encode(self, &mut out)?;
        Ok(out)
    }

    /// 解码恰好一整帧；等价于自由函数 decode。
    pub fn decode(bytes: &[u8]) -> Result<Frame, Error> {
        decode(bytes)
    }
}

/// 编码一帧并追加到 out。校验顺序：kind 范围 -> flags 为 0 -> payload 上限。
///
/// 一帧一次 write_all 由调用方保证；本轮不负责写 socket。
pub fn encode(frame: &Frame, out: &mut Vec<u8>) -> Result<(), Error> {
    if !kind_in_range(frame.kind) {
        return Err(Error::UnknownKind(frame.kind));
    }
    if frame.flags != 0 {
        return Err(Error::BadFlags(frame.flags));
    }
    if frame.payload.len() > MAX_PAYLOAD {
        return Err(Error::PayloadTooLarge {
            len: frame.payload.len(),
        });
    }
    out.reserve(frame.encoded_len());
    out.extend_from_slice(&(frame.payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&frame.kind.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&frame.request_id.to_le_bytes());
    out.extend_from_slice(&frame.payload);
    Ok(())
}

/// 解码一帧。输入必须恰好是一整帧（12 + payload_len）；短了或多了都报
/// Decode 错误（帧边界判定归 FrameReader）。
pub fn decode(bytes: &[u8]) -> Result<Frame, Error> {
    if bytes.len() < HEADER_LEN {
        return Err(Error::Decode(format!(
            "frame header truncated: need {} bytes, got {}",
            HEADER_LEN,
            bytes.len()
        )));
    }
    let payload_len = read_u32(bytes, 0);
    if payload_len as usize > MAX_PAYLOAD {
        return Err(Error::PayloadTooLarge {
            len: payload_len as usize,
        });
    }
    let kind = read_u16(bytes, 4);
    if !kind_in_range(kind) {
        return Err(Error::UnknownKind(kind));
    }
    let flags = read_u16(bytes, 6);
    if flags != 0 {
        return Err(Error::BadFlags(flags));
    }
    let request_id = read_u32(bytes, 8);
    let needed = HEADER_LEN + payload_len as usize;
    if bytes.len() < needed {
        return Err(Error::Decode(format!(
            "frame payload truncated: need {} bytes, got {}",
            needed,
            bytes.len()
        )));
    }
    if bytes.len() > needed {
        return Err(Error::Decode(format!(
            "frame has {} trailing bytes after payload_len {}",
            bytes.len() - needed,
            payload_len
        )));
    }
    Ok(Frame {
        kind,
        flags: 0,
        request_id,
        payload: bytes[HEADER_LEN..].to_vec(),
    })
}

/// 阻塞式帧读取器：从字节流按 12 字节帧边界读出 Frame。
///
/// 半包状态由 read_exact 循环吸收：底层流一次只给几字节也能拼满一帧。
/// EOF 发生在帧边界或半帧中间都返回 Error::Io(UnexpectedEof)。
pub struct FrameReader<R> {
    inner: R,
}

impl<R> FrameReader<R> {
    /// 包装一个字节流读取器。
    pub fn new(inner: R) -> FrameReader<R> {
        FrameReader { inner }
    }

    /// 只读访问底层读取器。
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// 可写访问底层读取器。
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// 取回底层读取器。
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> FrameReader<R> {
    /// 阻塞读出下一整帧；对端 EOF（含半帧时 EOF）返回 Io(UnexpectedEof)。
    pub fn read_frame(&mut self) -> Result<Frame, Error> {
        let mut header = [0u8; HEADER_LEN];
        self.read_exact(&mut header, "frame header")?;

        let payload_len = read_u32(&header, 0);
        if payload_len as usize > MAX_PAYLOAD {
            return Err(Error::PayloadTooLarge {
                len: payload_len as usize,
            });
        }
        let kind = read_u16(&header, 4);
        if !kind_in_range(kind) {
            return Err(Error::UnknownKind(kind));
        }
        let flags = read_u16(&header, 6);
        if flags != 0 {
            return Err(Error::BadFlags(flags));
        }
        let request_id = read_u32(&header, 8);

        let mut payload = vec![0u8; payload_len as usize];
        self.read_exact(&mut payload, "frame payload")?;
        Ok(Frame {
            kind,
            flags: 0,
            request_id,
            payload,
        })
    }

    fn read_exact(&mut self, buf: &mut [u8], what: &str) -> Result<(), Error> {
        let mut filled = 0;
        while filled < buf.len() {
            match self.inner.read(&mut buf[filled..]) {
                Ok(0) => {
                    return Err(Error::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!("eof while reading {what}"),
                    )))
                }
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(Error::Io(e)),
            }
        }
        Ok(())
    }
}

/// 阻塞式帧写入器。一帧一次 write_all，保证帧不会交错。
pub struct FrameWriter<W> {
    inner: W,
}

impl<W: Write> FrameWriter<W> {
    /// 包装一个字节流写入器。
    pub fn new(inner: W) -> FrameWriter<W> {
        FrameWriter { inner }
    }

    /// 写出一整帧：编码后单次 write_all。
    pub fn write_frame(&mut self, frame: &Frame) -> Result<(), Error> {
        let mut bytes = Vec::with_capacity(frame.encoded_len());
        encode(frame, &mut bytes)?;
        self.inner.write_all(&bytes).map_err(Error::Io)
    }

    /// 刷出底层写入器。
    pub fn flush(&mut self) -> Result<(), Error> {
        self.inner.flush().map_err(Error::Io)
    }

    /// 只读访问底层写入器。
    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    /// 可写访问底层写入器。
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    /// 取回底层写入器。
    pub fn into_inner(self) -> W {
        self.inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_layout_is_little_endian() {
        let frame = Frame::new(3, 7, b"abc".to_vec()).expect("frame must build");
        let bytes = frame.encode().expect("frame must encode");
        assert_eq!(bytes.len(), HEADER_LEN + 3);
        assert_eq!(&bytes[0..4], &3u32.to_le_bytes());
        assert_eq!(&bytes[4..6], &3u16.to_le_bytes());
        assert_eq!(&bytes[6..8], &[0u8, 0u8]);
        assert_eq!(&bytes[8..12], &7u32.to_le_bytes());
    }
}
