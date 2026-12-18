//! Transport 抽象：UI 与 core 只通过 Frame 交互，不感知底层是 socket 还是同进程通道。
//!
//! 契约：send 一帧一次原子写；recv_timeout 是握手指令/心跳的唯一超时入口
//! （超时返回 Ok(None)，对端关闭返回 ConnectionClosed）；recv 是阻塞便利方法。

use std::time::Duration;

use crate::error::Error;
use crate::frame::Frame;

/// 双向帧通道。实现必须保证单帧原子写（一帧不会被其它帧交错）。
pub trait Transport: Send + Sync {
    /// 发送一帧；一次 write_all，不允许与其它帧交错。
    fn send(&self, frame: Frame) -> Result<(), Error>;
    /// 带超时读取下一帧；超时返回 Ok(None)，对端关闭返回 Err(ConnectionClosed)。
    fn recv_timeout(&self, timeout: Duration) -> Result<Option<Frame>, Error>;
    /// 阻塞读取下一帧（内部循环 recv_timeout）；对端关闭返回错误。
    fn recv(&self) -> Result<Frame, Error> {
        loop {
            if let Some(frame) = self.recv_timeout(Duration::from_millis(250))? {
                return Ok(frame);
            }
        }
    }
}

/// 供多个持有者共享的传输句柄。
pub type TransportHandle = std::sync::Arc<dyn Transport>;
