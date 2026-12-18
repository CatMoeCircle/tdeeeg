//! Transport 层验收：in-process 双向往返、recv_timeout 超时（阻塞等待放独立线程）、
//! 共享 TransportHandle 并发写，以及本地 socket 的真实连接往返。
//!
//! 契约见 docs/multiprocess/02-ipc-protocol.md 第 4 节（帧/单写者）与第 13 节（测试策略）。

use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use tdeeeg_ipc::{
    error::Error,
    frame::Frame,
    local, pair,
    transport::{Transport, TransportHandle},
};

/// 消息表里的 kind（契约第 5 节）：REQUEST=3 / RESPONSE=4 / UPDATE=5。
const REQUEST: u16 = 3;
const RESPONSE: u16 = 4;
const UPDATE: u16 = 5;
const PING: u16 = 8;

fn frame(kind: u16, request_id: u32, payload: &[u8]) -> Frame {
    Frame::new(kind, request_id, payload.to_vec()).expect("测试帧必须合法")
}

fn assert_frame(actual: &Frame, kind: u16, request_id: u32, payload: &[u8]) {
    assert_eq!(actual.kind, kind, "kind 不符");
    assert_eq!(actual.flags, 0, "flags 必须为 0");
    assert_eq!(actual.request_id, request_id, "request_id 不符");
    assert_eq!(actual.payload.as_slice(), payload, "payload 不符");
}

#[test]
fn in_process_bidirectional_round_trip() {
    let (ui, core) = pair();

    // UI → core：TDLib 原始 JSON 字节直通。
    let payload = br#"{"@type":"getMe","@extra":7}"#;
    ui.send(frame(REQUEST, 7, payload)).expect("UI → core 发送失败");
    let received = core
        .recv_timeout(Duration::from_secs(5))
        .expect("core 接收失败")
        .expect("core 应在超时前收到 REQUEST");
    assert_frame(&received, REQUEST, 7, payload);

    // core → UI：回包带同一个 request_id。
    let payload = br#"{"@type":"ok","@extra":7}"#;
    core.send(frame(RESPONSE, 7, payload)).expect("core → UI 发送失败");
    let received = ui
        .recv_timeout(Duration::from_secs(5))
        .expect("UI 接收失败")
        .expect("UI 应在超时前收到 RESPONSE");
    assert_frame(&received, RESPONSE, 7, payload);

    // core → UI：无 @extra 的主动 update。
    core.send(frame(UPDATE, 0, br#"{"@type":"updateOption"}"#))
        .expect("core → UI 发送失败");
    let received = ui
        .recv_timeout(Duration::from_secs(5))
        .expect("UI 接收失败")
        .expect("UI 应在超时前收到 UPDATE");
    assert_frame(&received, UPDATE, 0, br#"{"@type":"updateOption"}"#);
}

#[test]
fn recv_timeout_returns_none_and_keeps_stream_in_sync() {
    let (ui, core) = pair();

    let started = Instant::now();
    let none = core
        .recv_timeout(Duration::from_millis(80))
        .expect("超时不应是错误");
    let elapsed = started.elapsed();
    assert!(none.is_none(), "没有帧时应返回 Ok(None)");
    assert!(
        elapsed >= Duration::from_millis(80),
        "recv_timeout 至少等满超时，实际 {elapsed:?}"
    );

    // 超时之后照常收发：既不能丢帧，也不能错位。
    ui.send(frame(REQUEST, 1, b"a")).expect("发送失败");
    ui.send(frame(REQUEST, 2, b"bb")).expect("发送失败");
    let first = core.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let second = core.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(first.request_id, 1);
    assert_eq!(second.request_id, 2);
    assert_eq!(first.payload, b"a");
    assert_eq!(second.payload, b"bb");
}

#[test]
fn blocking_recv_in_its_own_thread_wakes_up_on_send() {
    // 阻塞读取放独立线程：验证 recv 确实在等，且被另一线程的 send 唤醒。
    let (ui, core) = pair();
    let reader = thread::spawn(move || core.recv().expect("读线程应收到帧"));

    thread::sleep(Duration::from_millis(20));
    ui.send(frame(UPDATE, 0, b"late")).expect("发送失败");

    let received = reader.join().expect("读线程 panic");
    assert_frame(&received, UPDATE, 0, b"late");
}

#[test]
fn shared_transport_handle_sends_from_another_thread() {
    let (ui, core) = pair();
    let handle: TransportHandle = Arc::new(ui);
    let writer = Arc::clone(&handle);
    let sender = thread::spawn(move || {
        for index in 0..64u32 {
            let payload = vec![index as u8; 32];
            writer
                .send(frame(REQUEST, index, &payload))
                .expect("句柄发送失败");
        }
    });
    sender.join().expect("发送线程 panic");

    for index in 0..64u32 {
        let received = core
            .recv_timeout(Duration::from_secs(5))
            .expect("接收失败")
            .expect("应收到帧");
        assert_frame(&received, REQUEST, index, &[index as u8; 32]);
    }
}

#[test]
fn dropped_peer_reports_connection_closed() {
    let (ui, core) = pair();
    drop(ui);

    let error = core
        .recv_timeout(Duration::from_secs(1))
        .expect_err("对端 drop 后应报错");
    assert!(
        matches!(error, Error::ConnectionClosed),
        "应为 ConnectionClosed，实际 {error:?}"
    );
}

#[test]
fn boxed_transport_delegates() {
    let (ui, core) = pair();
    let boxed: Box<dyn Transport> = Box::new(ui);
    boxed.send(frame(PING, 0, b"")).expect("Box<dyn Transport> 发送失败");
    let received = core.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert_frame(&received, PING, 0, b"");
}

/// 每个测试用独立端点名，避免用例并行时撞名。
fn unique_name(tag: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);

    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("tdeeeg-ipc-test-{tag}-{}-{id}", std::process::id())
}

#[test]
fn local_socket_round_trip_covers_header_boundaries() {
    let name = unique_name("round-trip");
    let listener = local::bind(&name).expect("bind 失败");
    #[cfg(windows)]
    assert!(
        listener.name().starts_with(r"\\.\pipe\"),
        "Windows 端点应解析成命名管道路径: {}",
        listener.name()
    );
    #[cfg(unix)]
    assert!(
        listener.name().ends_with(".sock"),
        "Unix 端点应解析成 socket 文件: {}",
        listener.name()
    );

    // 用解析后的完整端点名连接，覆盖「完整名/路径直接使用」分支。
    let endpoint = listener.name().to_string();
    let client_thread = thread::spawn(move || local::connect(&endpoint).expect("connect 失败"));
    let server = listener.accept().expect("accept 失败");
    let client = client_thread.join().expect("客户端线程 panic");

    // client → server：TDLib 原始 JSON 字节直通。
    let payload = br#"{"@type":"getMe","@extra":11}"#;
    client.send(frame(REQUEST, 11, payload)).expect("发送失败");
    let received = server
        .recv_timeout(Duration::from_secs(5))
        .expect("接收失败")
        .expect("服务端应在超时前收到 REQUEST");
    assert_frame(&received, REQUEST, 11, payload);

    // server → client：12 字节帧头附近的长度边界，覆盖变长 payload 的两段式读取。
    // 写端用 try_clone 出的句柄，验证读写分离后仍是一帧一次写。
    let writer = server.try_clone().expect("try_clone 失败");
    for size in [0usize, 1, 11, 12, 13, 4096] {
        let payload: Vec<u8> = (0..size).map(|index| index as u8).collect();
        writer
            .send(frame(RESPONSE, size as u32, &payload))
            .expect("发送失败");
        let received = client
            .recv_timeout(Duration::from_secs(5))
            .expect("接收失败")
            .expect("客户端应在超时前收到 RESPONSE");
        assert_frame(&received, RESPONSE, size as u32, &payload);
    }
}

#[test]
fn local_socket_recv_timeout_returns_none() {
    let name = unique_name("recv-timeout");
    let listener = local::bind(&name).expect("bind 失败");
    let endpoint = listener.name().to_string();
    let client_thread = thread::spawn(move || local::connect(&endpoint).expect("connect 失败"));
    let server = listener.accept().expect("accept 失败");
    let _client = client_thread.join().expect("客户端线程 panic");

    let started = Instant::now();
    let none = server
        .recv_timeout(Duration::from_millis(60))
        .expect("超时不应是错误");
    assert!(none.is_none(), "没有帧时应返回 Ok(None)");
    assert!(
        started.elapsed() >= Duration::from_millis(60),
        "本地 socket 的 recv_timeout 至少等满超时，实际 {:?}",
        started.elapsed()
    );
}

#[test]
fn local_accept_timeout_returns_none_when_nobody_connects() {
    let name = unique_name("accept-timeout");
    let listener = local::bind(&name).expect("bind 失败");

    let started = Instant::now();
    let accepted = listener
        .accept_timeout(Duration::from_millis(60))
        .expect("accept_timeout 不应报错");
    assert!(accepted.is_none(), "没人连接时应返回 Ok(None)");
    assert!(
        started.elapsed() >= Duration::from_millis(60),
        "accept_timeout 至少等满超时，实际 {:?}",
        started.elapsed()
    );
}
