//! 帧层边界用例（）：正常往返、>16MiB、非法 kind、flags、长度不符、
//! 半包、粘包、截断与对端 EOF。全部走公共 API，不依赖内部实现。

use std::io::{self, Cursor, Read, Write};

use tdeeeg_ipc::error::Error;
use tdeeeg_ipc::frame::{
    decode, encode, Frame, FrameReader, FrameWriter, HEADER_LEN, KIND_MAX, KIND_MIN, MAX_PAYLOAD,
};

fn frame(kind: u16, request_id: u32, payload: &[u8]) -> Frame {
    Frame::new(kind, request_id, payload.to_vec()).expect("测试帧应可构造")
}

fn raw_header(payload_len: u32, kind: u16, flags: u16, request_id: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + payload_len as usize);
    out.extend_from_slice(&payload_len.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&request_id.to_le_bytes());
    out
}

#[test]
fn roundtrip_preserves_kind_request_id_payload() {
    let original = frame(3, 7, b"td-json-bytes");
    let bytes = original.encode().expect("编码应成功");
    assert_eq!(bytes.len(), HEADER_LEN + original.payload.len());
    assert_eq!(&bytes[0..4], &(original.payload.len() as u32).to_le_bytes());
    assert_eq!(&bytes[4..6], &3u16.to_le_bytes());
    assert_eq!(&bytes[6..8], &[0u8, 0u8]);
    assert_eq!(&bytes[8..12], &7u32.to_le_bytes());
    let decoded = decode(&bytes).expect("解码应成功");
    assert_eq!(decoded, original);
    assert_eq!(decoded.request_id, 7);
    assert_eq!(decoded.kind, 3);
    assert_eq!(decoded.flags, 0);
    assert_eq!(original.encoded_len(), bytes.len());
}

#[test]
fn roundtrip_all_kinds() {
    for kind in KIND_MIN..=KIND_MAX {
        let payload = vec![kind as u8; kind as usize];
        let original = frame(kind, kind as u32, &payload);
        let bytes = original.encode().expect("编码应成功");
        let decoded = decode(&bytes).expect("解码应成功");
        assert_eq!(decoded, original);
        assert_eq!(decoded.kind, kind);
    }
}

#[test]
fn roundtrip_empty_payload() {
    let original = frame(8, 0, b"");
    let bytes = original.encode().expect("编码应成功");
    assert_eq!(bytes.len(), HEADER_LEN);
    assert_eq!(decode(&bytes).expect("解码应成功"), original);
}

#[test]
fn encode_appends_to_caller_buffer() {
    let original = frame(3, 1, b"abc");
    let mut out = vec![0xAAu8; 4];
    encode(&original, &mut out).expect("编码应成功");
    assert_eq!(&out[..4], &[0xAA; 4]);
    assert_eq!(out.len(), 4 + original.encoded_len());
    let appended = decode(&out[4..]).expect("解码应成功");
    assert_eq!(appended, original);
}

#[test]
fn roundtrip_request_id_boundaries() {
    for request_id in [0u32, 1, u32::MAX] {
        let original = frame(4, request_id, b"x");
        let bytes = original.encode().expect("编码应成功");
        assert_eq!(decode(&bytes).expect("解码应成功").request_id, request_id);
    }
}

#[test]
fn rejects_payload_over_limit() {
    let oversized = Frame {
        kind: 5,
        flags: 0,
        request_id: 1,
        payload: vec![0u8; MAX_PAYLOAD + 1],
    };
    match encode(&oversized, &mut Vec::new()) {
        Err(Error::PayloadTooLarge { len }) => assert_eq!(len, MAX_PAYLOAD + 1),
        other => panic!("应拒绝超限 payload，得到 {:?}", other),
    }
    assert!(matches!(
        Frame::new(5, 1, vec![0u8; MAX_PAYLOAD + 1]),
        Err(Error::PayloadTooLarge { .. })
    ));

    let header = raw_header((MAX_PAYLOAD as u32).saturating_add(1), 5, 0, 1);
    match decode(&header) {
        Err(Error::PayloadTooLarge { len }) => assert_eq!(len, MAX_PAYLOAD + 1),
        other => panic!("超限 payload_len 应先报 PayloadTooLarge，得到 {:?}", other),
    }
    match decode(&raw_header(u32::MAX, 5, 0, 1)) {
        Err(Error::PayloadTooLarge { len }) => assert_eq!(len, u32::MAX as usize),
        other => panic!("u32::MAX 长度应报 PayloadTooLarge，得到 {:?}", other),
    }
}

#[test]
fn rejects_unknown_kind() {
    for kind in [0u16, 15, 65535] {
        let bytes = raw_header(0, kind, 0, 0);
        match decode(&bytes) {
            Err(Error::UnknownKind(actual)) => assert_eq!(actual, kind),
            other => panic!("kind={} 应报 UnknownKind，得到 {:?}", kind, other),
        }
    }
    let bad = Frame {
        kind: 0,
        flags: 0,
        request_id: 0,
        payload: Vec::new(),
    };
    assert!(matches!(encode(&bad, &mut Vec::new()), Err(Error::UnknownKind(0))));
    assert!(matches!(Frame::new(15, 0, Vec::new()), Err(Error::UnknownKind(15))));
}

#[test]
fn rejects_nonzero_flags() {
    for flags in [1u16, 0x0002, 0x8000, 0xFFFF] {
        let bytes = raw_header(0, 8, flags, 0);
        match decode(&bytes) {
            Err(Error::BadFlags(actual)) => assert_eq!(actual, flags),
            other => panic!("flags={} 应报 BadFlags，得到 {:?}", flags, other),
        }
    }
    let bad = Frame {
        kind: 8,
        flags: 1,
        request_id: 0,
        payload: Vec::new(),
    };
    assert!(matches!(encode(&bad, &mut Vec::new()), Err(Error::BadFlags(1))));
    assert!(matches!(Frame::with_flags(8, 1, 0, Vec::new()), Err(Error::BadFlags(1))));
}

#[test]
fn rejects_payload_len_mismatch() {
    let bytes = raw_header(4, 3, 0, 2);
    match decode(&bytes) {
        Err(Error::Decode(message)) => assert!(message.contains("truncated")),
        other => panic!("缺 payload 应报 Decode，得到 {:?}", other),
    }
    let mut long = raw_header(4, 3, 0, 2);
    long.extend_from_slice(&[1u8, 2, 3, 4, 5]);
    match decode(&long) {
        Err(Error::Decode(message)) => assert!(message.contains("trailing")),
        other => panic!("多字节应报 Decode，得到 {:?}", other),
    }
    let mut empty_with_extra = raw_header(0, 8, 0, 0);
    empty_with_extra.push(0xFF);
    assert!(matches!(decode(&empty_with_extra), Err(Error::Decode(_))));
}

#[test]
fn rejects_truncated_header() {
    let short = [0u8; HEADER_LEN - 1];
    assert!(matches!(decode(&short), Err(Error::Decode(_))));
}

#[test]
fn frame_reader_reads_half_packets() {
    let frames = [
        frame(8, 0, b""),
        frame(3, 1, b"hello"),
        frame(5, 0, &[9u8; 100]),
    ];
    let mut stream = Vec::new();
    for f in &frames {
        stream.extend_from_slice(&f.encode().expect("编码应成功"));
    }
    for chunk in [1usize, 2, 5, 11] {
        let mut reader = FrameReader::new(ChunkedReader::new(stream.clone(), chunk));
        for expected in &frames {
            let actual = reader.read_frame().expect("半包读取应成功");
            assert_eq!(&actual, expected);
        }
        assert!(
            matches!(reader.read_frame(), Err(Error::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof),
            "chunk={} 读取完后应是 UnexpectedEof",
            chunk
        );
    }
}

#[test]
fn frame_reader_reads_sticky_frames() {
    let frames = [frame(8, 0, b""), frame(4, 5, b"one"), frame(5, 0, b"two-two")];
    let mut sink = Vec::new();
    {
        let mut writer = FrameWriter::new(&mut sink);
        writer.write_frame(&frames[0]).expect("写入应成功");
        writer.write_frame(&frames[1]).expect("写入应成功");
        writer.write_frame(&frames[2]).expect("写入应成功");
        writer.flush().expect("flush 应成功");
    }
    let mut reader = FrameReader::new(Cursor::new(sink));
    for expected in &frames {
        assert_eq!(reader.read_frame().expect("粘包读取应成功"), *expected);
    }
    assert!(matches!(reader.read_frame(), Err(Error::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof));
}

#[test]
fn frame_reader_reports_eof_mid_frame() {
    let f = frame(5, 0, b"abcdef");
    let bytes = f.encode().expect("编码应成功");
    let cut = bytes[..HEADER_LEN + 2].to_vec();
    let mut reader = FrameReader::new(Cursor::new(cut));
    match reader.read_frame() {
        Err(Error::Io(e)) => assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof),
        other => panic!("半包 EOF 应报 Io(UnexpectedEof)，得到 {:?}", other),
    }
}

#[test]
fn frame_reader_reports_eof_at_frame_boundary() {
    let mut reader = FrameReader::new(Cursor::new(Vec::<u8>::new()));
    match reader.read_frame() {
        Err(Error::Io(e)) => assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof),
        other => panic!("空流应报 Io(UnexpectedEof)，得到 {:?}", other),
    }
}

#[test]
fn frame_reader_rejects_bad_header_from_stream() {
    let mut reader = FrameReader::new(Cursor::new(raw_header(0, 0, 0, 0)));
    assert!(matches!(reader.read_frame(), Err(Error::UnknownKind(0))));
}

#[test]
fn frame_writer_writes_one_whole_frame_per_call() {
    let f = frame(3, 11, b"abc");
    let mut sink = RecordingWriter::default();
    let mut writer = FrameWriter::new(sink.clone());
    writer.write_frame(&f).expect("写入应成功");
    writer.flush().expect("flush 应成功");
    assert_eq!(sink.writes, Vec::<Vec<u8>>::new());
    sink = writer.into_inner();
    assert_eq!(sink.writes.len(), 1, "一帧应只有一次 write_all");
    assert_eq!(sink.writes[0], f.encode().expect("编码应成功"));
}

#[test]
fn decode_never_panics_on_garbage() {
    for len in 0..=HEADER_LEN + 8 {
        let mut bytes = vec![0xFFu8; len];
        if len >= HEADER_LEN {
            bytes[0..4].copy_from_slice(&0u32.to_le_bytes());
            bytes[4..6].copy_from_slice(&1u16.to_le_bytes());
            bytes[6..8].copy_from_slice(&0u16.to_le_bytes());
        }
        let _ = decode(&bytes);
    }
}

struct ChunkedReader {
    data: Vec<u8>,
    pos: usize,
    chunk: usize,
}

impl ChunkedReader {
    fn new(data: Vec<u8>, chunk: usize) -> Self {
        ChunkedReader {
            data,
            pos: 0,
            chunk: chunk.max(1),
        }
    }
}

impl Read for ChunkedReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.data.len() - self.pos;
        if remaining == 0 {
            return Ok(0);
        }
        let n = self.chunk.min(buf.len()).min(remaining);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[derive(Clone, Default)]
struct RecordingWriter {
    writes: Vec<Vec<u8>>,
}

impl Write for RecordingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.writes.push(buf.to_vec());
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
