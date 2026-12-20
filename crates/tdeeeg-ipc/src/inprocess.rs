//! 同进程 Transport：用于 P0 测试与 dual-process 关闭时的回退路径。

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::Duration;

use crate::error::Error;
use crate::frame::Frame;
use crate::transport::Transport;

/// 同进程连接的一端。
pub struct InProcessTransport {
    tx: Sender<Frame>,
    rx: Mutex<Receiver<Frame>>,
}

impl InProcessTransport {
    /// 建立一对互相投递 Frame 的端点。
    pub fn pair() -> (InProcessTransport, InProcessTransport) {
        let (tx_a, rx_a) = channel::<Frame>();
        let (tx_b, rx_b) = channel::<Frame>();
        (
            InProcessTransport {
                tx: tx_a,
                rx: Mutex::new(rx_b),
            },
            InProcessTransport {
                tx: tx_b,
                rx: Mutex::new(rx_a),
            },
        )
    }
}

impl Transport for InProcessTransport {
    fn send(&self, frame: Frame) -> Result<(), Error> {
        self.tx.send(frame).map_err(|_| Error::ConnectionClosed)
    }

    fn recv_timeout(&self, timeout: Duration) -> Result<Option<Frame>, Error> {
        let receiver = self
            .rx
            .lock()
            .map_err(|_| Error::Decode("in-process receiver poisoned".into()))?;
        match receiver.recv_timeout(timeout) {
            Ok(frame) => Ok(Some(frame)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(Error::ConnectionClosed),
        }
    }
}

/// 建立一对互相投递 Frame 的端点（供 crate 根 re-export）。
pub fn pair() -> (InProcessTransport, InProcessTransport) {
    InProcessTransport::pair()
}
