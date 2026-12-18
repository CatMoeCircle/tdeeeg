//! tdeeeg-ipc：UI 进程与 core 进程之间的控制面契约 crate。
//!
//! 设计见 `docs/multiprocess/02-ipc-protocol.md`：12 字节定长帧、kind 1..=14、
//! Request/Response/Update 内是原始 TDLib JSON 字节、Transport 只收发 `Frame`。
//! 本 crate 不依赖 tokio / eframe，UI 与 core 共用同一套字节契约。

pub mod error;
pub mod frame;
pub mod inprocess;
pub mod local;
pub mod message;
pub mod transport;

pub use error::{Error, Result};
pub use frame::{decode, encode, Frame, FrameReader, FrameWriter, HEADER_LEN, MAX_PAYLOAD};
pub use inprocess::{pair, InProcessTransport};
pub use message::{
    AccountOp, DataRef, Event, FrameFormat, Hello, HelloAck, Message, Request, Response, Role,
    ShmAnnex, ShmReady, Shutdown, Update, DATA_REF_BYTES, PROTOCOL_VERSION,
};
pub use transport::{Transport, TransportHandle};
