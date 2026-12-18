//! IPC 消息类型与 payload 编解码。
//!
//! 线格式见 `docs/multiprocess/02-ipc-protocol.md` §5：
//! - Request/Response/Update 里是原始 TDLib JSON 字节（不解析、不改写）；
//! - DataRef 是固定 22 字节小端；
//! - 其余控制结构走 postcard（serde）。
//!
//! 本模块只做字节编解码，不接触 socket；长度上限由 frame 层统一执行。

use serde::{Deserialize, Serialize};

use crate::error::Error;

/// 一条 DataRef 的固定字节数（u16 tag + u32 slot + u32 len + u64 seq + u32 epoch）。
pub const DATA_REF_BYTES: usize = 22;

/// 协议版本：握手时校验；帧格式/消息语义变化必须 +1。
pub const PROTOCOL_VERSION: u16 = 1;

/// 握手里的进程角色。线格式用 u8：1=UI、2=core、3=worker（不用 serde 的 0 基索引）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Ui = 1,
    Core = 2,
    Worker = 3,
}

impl Role {
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Ui),
            2 => Some(Self::Core),
            3 => Some(Self::Worker),
            _ => None,
        }
    }
}

impl Serialize for Role {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.as_u8())
    }
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = u8::deserialize(deserializer)?;
        Role::from_u8(raw).ok_or_else(|| serde::de::Error::custom(format!("未知 role: {raw}")))
    }
}

/// HELLO：core 连上 UI 后的第一帧。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u16,
    pub abi: u16,
    pub role: Role,
    pub pid: u32,
    pub build_id: String,
    pub app_dir: String,
    pub data_dir: String,
    pub nonce: u64,
}

/// HELLO_ACK：UI 对 HELLO 的应答（握手结果）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloAck {
    pub accepted: bool,
    pub reason: String,
    pub build_id: String,
    pub pid: u32,
    pub epoch: u32,
}

/// TDLib 请求：account + 原始 JSON。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub account: String,
    pub json: Vec<u8>,
}

/// TDLib 回包：account + 原始 JSON（含 @extra）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub account: String,
    pub json: Vec<u8>,
}

/// TDLib 主动 update：account + 原始 JSON（无 @extra）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub account: String,
    pub json: Vec<u8>,
}

/// 控制面错误/状态事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub code: u16,
    pub account: String,
    pub message: String,
}

/// 账户生命周期命令：1=open、2=close、3=reinit、4=shutdown_all、5=remove。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountOp {
    pub op: u8,
    pub account: String,
    pub dir: String,
}

/// 优雅退出请求。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shutdown {
    pub graceful: bool,
}

/// 共享内存槽位描述符（22 字节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataRef {
    pub tag: u16,
    pub slot: u32,
    pub len: u32,
    pub seq: u64,
    pub epoch: u32,
}

/// 段宣告：UI 创建/重建共享内存段后下发给生产者。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShmAnnex {
    pub path: String,
    pub total_bytes: u64,
    pub abi_version: u32,
    pub epoch: u32,
}

/// 段 attach 校验结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShmReady {
    pub accepted: bool,
    pub epoch: u32,
    pub producer_pid: u32,
    pub reason: String,
}

/// 帧几何/像素格式声明。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameFormat {
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
}

/// kind 编号（1..=14），必须与 docs/multiprocess/02-ipc-protocol.md §5 一致。
pub const KIND_HELLO: u16 = 1;
pub const KIND_HELLO_ACK: u16 = 2;
pub const KIND_REQUEST: u16 = 3;
pub const KIND_RESPONSE: u16 = 4;
pub const KIND_UPDATE: u16 = 5;
pub const KIND_EVENT: u16 = 6;
pub const KIND_ACCOUNT_OP: u16 = 7;
pub const KIND_PING: u16 = 8;
pub const KIND_PONG: u16 = 9;
pub const KIND_SHUTDOWN: u16 = 10;
pub const KIND_DATA_REF: u16 = 11;
pub const KIND_SHM_ANNEX: u16 = 12;
pub const KIND_SHM_READY: u16 = 13;
pub const KIND_FRAME_FORMAT: u16 = 14;

/// 所有消息的公共封装。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Hello(Hello),
    HelloAck(HelloAck),
    Request(Request),
    Response(Response),
    Update(Update),
    Event(Event),
    AccountOp(AccountOp),
    Ping,
    Pong,
    Shutdown(Shutdown),
    DataRef(DataRef),
    ShmAnnex(ShmAnnex),
    ShmReady(ShmReady),
    FrameFormat(FrameFormat),
}

impl Message {
    pub fn kind(&self) -> u16 {
        match self {
            Self::Hello(_) => KIND_HELLO,
            Self::HelloAck(_) => KIND_HELLO_ACK,
            Self::Request(_) => KIND_REQUEST,
            Self::Response(_) => KIND_RESPONSE,
            Self::Update(_) => KIND_UPDATE,
            Self::Event(_) => KIND_EVENT,
            Self::AccountOp(_) => KIND_ACCOUNT_OP,
            Self::Ping => KIND_PING,
            Self::Pong => KIND_PONG,
            Self::Shutdown(_) => KIND_SHUTDOWN,
            Self::DataRef(_) => KIND_DATA_REF,
            Self::ShmAnnex(_) => KIND_SHM_ANNEX,
            Self::ShmReady(_) => KIND_SHM_READY,
            Self::FrameFormat(_) => KIND_FRAME_FORMAT,
        }
    }

    /// 编码 payload（不含 12 字节帧头）。
    pub fn encode_payload(&self) -> Result<Vec<u8>, Error> {
        match self {
            Self::Request(request) => encode_account_json(&request.account, &request.json),
            Self::Response(response) => encode_account_json(&response.account, &response.json),
            Self::Update(update) => encode_account_json(&update.account, &update.json),
            Self::Event(event) => {
                let mut out = Vec::new();
                out.extend_from_slice(&event.code.to_le_bytes());
                push_string(&mut out, &event.account);
                push_string(&mut out, &event.message);
                Ok(out)
            }
            Self::AccountOp(op) => {
                let mut out = Vec::with_capacity(9 + op.account.len() + op.dir.len());
                out.push(op.op);
                push_string(&mut out, &op.account);
                push_string(&mut out, &op.dir);
                Ok(out)
            }
            Self::DataRef(data_ref) => {
                let mut out = Vec::with_capacity(DATA_REF_BYTES);
                out.extend_from_slice(&data_ref.tag.to_le_bytes());
                out.extend_from_slice(&data_ref.slot.to_le_bytes());
                out.extend_from_slice(&data_ref.len.to_le_bytes());
                out.extend_from_slice(&data_ref.seq.to_le_bytes());
                out.extend_from_slice(&data_ref.epoch.to_le_bytes());
                Ok(out)
            }
            Self::Ping | Self::Pong => Ok(Vec::new()),
            Self::Hello(value) => postcard::to_allocvec(value).map_err(decode_error),
            Self::HelloAck(value) => postcard::to_allocvec(value).map_err(decode_error),
            Self::Shutdown(value) => postcard::to_allocvec(value).map_err(decode_error),
            Self::ShmAnnex(value) => postcard::to_allocvec(value).map_err(decode_error),
            Self::ShmReady(value) => postcard::to_allocvec(value).map_err(decode_error),
            Self::FrameFormat(value) => postcard::to_allocvec(value).map_err(decode_error),
        }
    }

    /// 按 kind 解码 payload。
    pub fn decode_payload(kind: u16, bytes: &[u8]) -> Result<Self, Error> {
        match kind {
            KIND_HELLO => Ok(Self::Hello(decode_postcard(bytes)?)),
            KIND_HELLO_ACK => Ok(Self::HelloAck(decode_postcard(bytes)?)),
            KIND_REQUEST => {
                let (account, json) = decode_account_json(bytes)?;
                Ok(Self::Request(Request { account, json }))
            }
            KIND_RESPONSE => {
                let (account, json) = decode_account_json(bytes)?;
                Ok(Self::Response(Response { account, json }))
            }
            KIND_UPDATE => {
                let (account, json) = decode_account_json(bytes)?;
                Ok(Self::Update(Update { account, json }))
            }
            KIND_EVENT => {
                let mut cursor = 0usize;
                let code = read_u16(bytes, &mut cursor)?;
                let account = read_string(bytes, &mut cursor)?;
                let message = read_string(bytes, &mut cursor)?;
                require_end(bytes, cursor)?;
                Ok(Self::Event(Event {
                    code,
                    account,
                    message,
                }))
            }
            KIND_ACCOUNT_OP => {
                let mut cursor = 0usize;
                let op = read_u8(bytes, &mut cursor)?;
                let account = read_string(bytes, &mut cursor)?;
                let dir = read_string(bytes, &mut cursor)?;
                require_end(bytes, cursor)?;
                Ok(Self::AccountOp(AccountOp { op, account, dir }))
            }
            KIND_PING => {
                if bytes.is_empty() {
                    Ok(Self::Ping)
                } else {
                    Err(Error::Decode("PING payload 必须为空".into()))
                }
            }
            KIND_PONG => {
                if bytes.is_empty() {
                    Ok(Self::Pong)
                } else {
                    Err(Error::Decode("PONG payload 必须为空".into()))
                }
            }
            KIND_SHUTDOWN => Ok(Self::Shutdown(decode_postcard(bytes)?)),
            KIND_DATA_REF => {
                if bytes.len() != DATA_REF_BYTES {
                    return Err(Error::Decode(format!(
                        "DataRef 长度必须是 {DATA_REF_BYTES}，实际 {}",
                        bytes.len()
                    )));
                }
                Ok(Self::DataRef(DataRef {
                    tag: u16::from_le_bytes([bytes[0], bytes[1]]),
                    slot: u32::from_le_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]),
                    len: u32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]),
                    seq: u64::from_le_bytes([
                        bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15], bytes[16],
                        bytes[17],
                    ]),
                    epoch: u32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]),
                }))
            }
            KIND_SHM_ANNEX => Ok(Self::ShmAnnex(decode_postcard(bytes)?)),
            KIND_SHM_READY => Ok(Self::ShmReady(decode_postcard(bytes)?)),
            KIND_FRAME_FORMAT => Ok(Self::FrameFormat(decode_postcard(bytes)?)),
            other => Err(Error::UnknownKind(other)),
        }
    }
}

fn decode_error(error: postcard::Error) -> Error {
    Error::Decode(format!("postcard: {error}"))
}

fn decode_postcard<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    let (value, remaining) =
        postcard::take_from_bytes::<T>(bytes).map_err(decode_error)?;
    if !remaining.is_empty() {
        return Err(Error::Decode(format!(
            "postcard 尾部有 {} 字节多余数据",
            remaining.len()
        )));
    }
    Ok(value)
}

fn encode_account_json(account: &str, json: &[u8]) -> Result<Vec<u8>, Error> {
    let account_len = u32::try_from(account.len())
        .map_err(|_| Error::Decode("account 过长".into()))?;
    let mut out = Vec::with_capacity(4 + account.len() + json.len());
    out.extend_from_slice(&account_len.to_le_bytes());
    out.extend_from_slice(account.as_bytes());
    out.extend_from_slice(json);
    Ok(out)
}

fn decode_account_json(bytes: &[u8]) -> Result<(String, Vec<u8>), Error> {
    let mut cursor = 0usize;
    let account = read_string(bytes, &mut cursor)?;
    let json = bytes[cursor..].to_vec();
    Ok((account, json))
}

fn push_string(out: &mut Vec<u8>, value: &str) {
    let len = u32::try_from(value.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(value.as_bytes());
}

fn read_u8(bytes: &[u8], cursor: &mut usize) -> Result<u8, Error> {
    let value = *bytes
        .get(*cursor)
        .ok_or_else(|| Error::Decode("payload 提前结束（u8）".into()))?;
    *cursor += 1;
    Ok(value)
}

fn read_u16(bytes: &[u8], cursor: &mut usize) -> Result<u16, Error> {
    if bytes.len() < *cursor + 2 {
        return Err(Error::Decode("payload 提前结束（u16）".into()));
    }
    let value = u16::from_le_bytes([bytes[*cursor], bytes[*cursor + 1]]);
    *cursor += 2;
    Ok(value)
}

fn read_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32, Error> {
    if bytes.len() < *cursor + 4 {
        return Err(Error::Decode("payload 提前结束（u32）".into()));
    }
    let value = u32::from_le_bytes([
        bytes[*cursor],
        bytes[*cursor + 1],
        bytes[*cursor + 2],
        bytes[*cursor + 3],
    ]);
    *cursor += 4;
    Ok(value)
}

fn read_string(bytes: &[u8], cursor: &mut usize) -> Result<String, Error> {
    let len = read_u32(bytes, cursor)? as usize;
    let end = cursor
        .checked_add(len)
        .ok_or_else(|| Error::Decode("string 长度溢出".into()))?;
    if bytes.len() < end {
        return Err(Error::Decode("payload 提前结束（string）".into()));
    }
    let value = std::str::from_utf8(&bytes[*cursor..end])
        .map_err(|error| Error::Decode(format!("UTF-8: {error}")))?;
    *cursor = end;
    Ok(value.to_owned())
}

fn require_end(bytes: &[u8], cursor: usize) -> Result<(), Error> {
    if cursor == bytes.len() {
        Ok(())
    } else {
        Err(Error::Decode(format!(
            "payload 尾部有 {} 字节多余数据",
            bytes.len() - cursor
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(message: Message) {
        let payload = message.encode_payload().expect("encode");
        let decoded =
            Message::decode_payload(message.kind(), &payload).expect("decode");
        assert_eq!(decoded, message);
    }

    #[test]
    fn all_kinds_roundtrip() {
        roundtrip(Message::Hello(Hello {
            protocol: 1,
            abi: 1,
            role: Role::Core,
            pid: 42,
            build_id: "b".into(),
            app_dir: "a".into(),
            data_dir: "d".into(),
            nonce: 7,
        }));
        roundtrip(Message::HelloAck(HelloAck {
            accepted: true,
            reason: String::new(),
            build_id: "b".into(),
            pid: 43,
            epoch: 9,
        }));
        roundtrip(Message::Request(Request {
            account: "0".into(),
            json: b"{\"@type\":\"getMe\"}".to_vec(),
        }));
        roundtrip(Message::Response(Response {
            account: "0".into(),
            json: b"{\"@type\":\"ok\"}".to_vec(),
        }));
        roundtrip(Message::Update(Update {
            account: "1".into(),
            json: b"{\"@type\":\"updateAuthorizationState\"}".to_vec(),
        }));
        roundtrip(Message::Event(Event {
            code: 2,
            account: "0".into(),
            message: "账户不存在".into(),
        }));
        roundtrip(Message::AccountOp(AccountOp {
            op: 3,
            account: "0".into(),
            dir: "/tmp/acc".into(),
        }));
        roundtrip(Message::Ping);
        roundtrip(Message::Pong);
        roundtrip(Message::Shutdown(Shutdown { graceful: true }));
        roundtrip(Message::DataRef(DataRef {
            tag: 1,
            slot: 2,
            len: 3,
            seq: 4,
            epoch: 5,
        }));
        roundtrip(Message::ShmAnnex(ShmAnnex {
            path: "/tmp/seg.shm".into(),
            total_bytes: 1024,
            abi_version: 1,
            epoch: 5,
        }));
        roundtrip(Message::ShmReady(ShmReady {
            accepted: true,
            epoch: 5,
            producer_pid: 77,
            reason: String::new(),
        }));
        roundtrip(Message::FrameFormat(FrameFormat {
            width: 1600,
            height: 900,
            pixel_format: 1,
        }));
    }

    #[test]
    fn data_ref_is_22_bytes() {
        let payload = Message::DataRef(DataRef { tag: 1, slot: 2, len: 3, seq: 4, epoch: 5 })
            .encode_payload()
            .unwrap();
        assert_eq!(payload.len(), DATA_REF_BYTES);
    }

    #[test]
    fn rejects_truncated_account_json() {
        let payload = b"\x02\x00\x00\x00a";
        assert!(Message::decode_payload(KIND_REQUEST, payload).is_err());
    }

    #[test]
    fn rejects_trailing_bytes_for_postcard() {
        let payload = b"extra";
        assert!(Message::decode_payload(KIND_HELLO, payload).is_err());
    }

    #[test]
    fn rejects_unknown_kind() {
        assert!(matches!(Message::decode_payload(99, &[]), Err(Error::UnknownKind(99))));
    }

    #[test]
    fn ping_payload_must_be_empty() {
        assert!(Message::decode_payload(KIND_PING, b"x").is_err());
        assert_eq!(Message::decode_payload(KIND_PING, &[]).unwrap(), Message::Ping);
    }
}
