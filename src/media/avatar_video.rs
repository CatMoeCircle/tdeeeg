//! 动态头像（`chatPhoto.animation`，MPEG4）→ RGBA 帧序列。
//!
//! 与视频贴纸（[`super::sticker_inprocess`]，VP9 + alpha）是**两条独立链路**：
//!
//! - 容器 / 编码是 Telegram 自己的 MP4（H.264，**没有 alpha**），不要求 `libvpx-vp9`；
//! - 不是贴纸那种「一屏几十格」的批量负载，同一时刻只有资料页 hero 一处（96pt）；
//! - 循环片段通常 2–5 秒、几十帧，整段预解码进图集后播放只换 UV，稳定态零解码。
//!
//! 解码走与查看器同一套 [`super::ffmpeg_decoder`]（硬解优先、失败自动退软解），
//! 输出直接缩放到目标方形画布；`sws` 的默认矩阵会把有限的视频范围铺满 0–255，
//! 头像不需要视频查看器那套色彩空间链路。
//!
//! 这里**不解音频**：动态头像没有音轨，`av_read_frame` 只挑视频流。

use std::ffi::CString;
use std::ptr;

use ffmpeg_sys_next as sys;

use super::ffmpeg_decoder::{self, SwsContext};

/// 单条动态头像的帧数上限（正常样本 2–5 秒、48–150 帧；防止坏文件无限出帧）。
const MAX_FRAMES: usize = 600;
/// 画布上限自保：合法画布由调用方（`sticker_frames::canvas_side` 同款档位）限制，
/// 这里只防异常尺寸导致巨量分配。
const MAX_SIDE: u32 = 512;
/// 解码器没给 duration、相邻 pts 也推不出来时的单帧兜底（25fps）。
const FALLBACK_FRAME_MS: i64 = 40;

/// 进程内解码出的一段 RGBA 帧序列（与 [`super::sticker_inprocess::DecodedFrames`] 同形状，
/// 但不共享实现：那条链路强制 `libvpx-vp9` 且按贴纸画布取整，这条走通用解码器）。
#[derive(Debug)]
pub struct DecodedFrames {
    /// 每帧 `side * side * 4` 字节，紧挨着排列。
    pub rgba: Vec<u8>,
    /// 与 `rgba` 一一对应的帧时长（毫秒）。
    pub durations_ms: Vec<u16>,
}

/// 这条链路是否可用：链接进来的 FFmpeg 里能找到 H.264 解码器。
///
/// 只查静态解码器表，不创建上下文；结果缓存一次。
pub fn available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let codec = unsafe { sys::avcodec_find_decoder(sys::AVCodecID::AV_CODEC_ID_H264) };
        if !codec.is_null() {
            return true;
        }
        // 兜底：部分构建把 H.264 只留成 openh264 / 硬解专用名。
        ["h264", "libopenh264", "h264_d3d11va", "h264_mediacodec"]
            .iter()
            .any(|name| {
                let Ok(c_name) = CString::new(*name) else {
                    return false;
                };
                !unsafe { sys::avcodec_find_decoder_by_name(c_name.as_ptr()) }.is_null()
            })
    })
}

/// 把一段动态头像解成 `side × side` 的 RGBA 帧序列（等比裁切居中，圆形头像不拉伸）。
///
/// 失败（文件损坏 / 没有视频轨 / 解不出帧）返回 `None`，调用方停在静态头像上。
pub fn decode(path: &std::path::Path, side: u32) -> Option<DecodedFrames> {
    if side == 0 || side > MAX_SIDE || !available() {
        trace(&format!("guard side={side} available={}", available()));
        return None;
    }
    let c_path = CString::new(path.to_string_lossy().as_bytes()).ok()?;

    let mut format: *mut sys::AVFormatContext = ptr::null_mut();
    let opened = unsafe {
        sys::avformat_open_input(
            &mut format,
            c_path.as_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if opened < 0 || format.is_null() {
        trace(&format!("avformat_open_input {opened}"));
        if !format.is_null() {
            unsafe { sys::avformat_close_input(&mut format) };
        }
        return None;
    }
    // 打开成功即交给 Session 兜底释放。
    let mut session = Session::default();
    session.format = format;
    if unsafe { sys::avformat_find_stream_info(session.format, ptr::null_mut()) } < 0 {
        trace("avformat_find_stream_info");
        return None;
    }

    let stream = find_video_stream(session.format)?;
    let time_base = unsafe { (*stream).time_base };
    let params = unsafe { (*stream).codecpar };
    if params.is_null() {
        return None;
    }
    // 与视频查看器同一条「硬解优先、失败退软解」路径（Windows D3D11VA / Android
    // MediaCodec 只解码到内存，不做 Surface 直出——头像没有 Surface）。
    let (codec, hardware) = ffmpeg_decoder::open_decoder(params).ok()?;
    session.codec = codec;
    session.hardware = hardware;
    if session.codec.is_null() {
        return None;
    }
    // 硬解协商出的帧落在显存里（hw_frames_ctx 非空），sws_scale 不认这种格式；
    // 下载缓冲跟查看器播放器同一模式提前分配好，见 convert_frame → ensure_software_frame。
    if session.hardware {
        session.sw_frame = unsafe { sys::av_frame_alloc() };
        if session.sw_frame.is_null() {
            return None;
        }
    }
    unsafe {
        (*session.codec).pkt_timebase = time_base;
    }
    session.packet = unsafe { sys::av_packet_alloc() };
    if session.packet.is_null() {
        return None;
    }
    session.frame = unsafe { sys::av_frame_alloc() };
    if session.frame.is_null() {
        return None;
    }

    let stream_index = unsafe { (*stream).index };
    let mut raw = RawFrames::default();
    loop {
        let read = unsafe { sys::av_read_frame(session.format, session.packet) };
        if read < 0 {
            break;
        }
        if unsafe { (*session.packet).stream_index } == stream_index
            && !send_packet(&mut session, side, time_base, &mut raw)
        {
            break;
        }
        unsafe { sys::av_packet_unref(session.packet) };
        if raw.pts_ms.len() >= MAX_FRAMES {
            break;
        }
    }
    // H.264 有参考帧缓冲：不 flush 会少最后几帧，循环接回第一帧时会看到跳变。
    let flushed = unsafe { sys::avcodec_send_packet(session.codec, ptr::null()) };
    if flushed >= 0 || flushed == sys::AVERROR_EOF {
        let _ = receive_frames(&mut session, side, time_base, &mut raw);
    }
    if raw.pts_ms.is_empty() {
        return None;
    }
    let durations_ms = frame_durations(&raw);
    Some(DecodedFrames {
        rgba: raw.rgba,
        durations_ms,
    })
}

fn trace(what: &str) {
    if std::env::var_os("TD_TRACE").is_some() {
        eprintln!("[avatar-video] 解码失败：{what}");
    }
}

fn find_video_stream(format: *mut sys::AVFormatContext) -> Option<*mut sys::AVStream> {
    let count = unsafe { (*format).nb_streams } as usize;
    for index in 0..count {
        let stream = unsafe { *(*format).streams.add(index) };
        if stream.is_null() {
            continue;
        }
        let params = unsafe { (*stream).codecpar };
        if params.is_null() {
            continue;
        }
        // 只要视频轨；MP4 里可能还有音频轨（动态头像没有，但坏文件可能有）。
        if unsafe { (*params).codec_type } == sys::AVMediaType::AVMEDIA_TYPE_VIDEO {
            return Some(stream);
        }
    }
    None
}

#[derive(Default)]
struct RawFrames {
    rgba: Vec<u8>,
    pts_ms: Vec<i64>,
    /// 解出的 `AVFrame::duration`（毫秒）；0 表示解码器没给，之后用相邻 pts 差补。
    explicit_ms: Vec<i64>,
}

struct Session {
    format: *mut sys::AVFormatContext,
    codec: *mut sys::AVCodecContext,
    packet: *mut sys::AVPacket,
    frame: *mut sys::AVFrame,
    sws: SwsContext,
    /// 缩放目标尺寸（等比放大到短边 = 画布边长，再在 CPU 侧居中裁出正方形）。
    scale: Option<(u32, u32)>,
    /// `open_decoder` 协商出的是否硬解；硬解帧要先转到 `sw_frame` 才能喂 `sws_scale`
    /// （同 `ffmpeg_player.rs::VideoDecoder` 的模式，见 `ensure_software_frame`）。
    hardware: bool,
    /// 硬解帧下载缓冲（`av_hwframe_transfer_data` 目标），仅硬解时分配。
    sw_frame: *mut sys::AVFrame,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            format: ptr::null_mut(),
            codec: ptr::null_mut(),
            packet: ptr::null_mut(),
            frame: ptr::null_mut(),
            sws: SwsContext::new(),
            scale: None,
            hardware: false,
            sw_frame: ptr::null_mut(),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            if !self.sw_frame.is_null() {
                sys::av_frame_free(&mut self.sw_frame);
            }
            if !self.frame.is_null() {
                sys::av_frame_free(&mut self.frame);
            }
            if !self.packet.is_null() {
                sys::av_packet_free(&mut self.packet);
            }
            if !self.codec.is_null() {
                ffmpeg_decoder::close_decoder(&mut self.codec);
            }
            if !self.format.is_null() {
                sys::avformat_close_input(&mut self.format);
            }
        }
    }
}

/// 等比缩放的中间尺寸：短边正好等于画布边长，长边按比例放大（≥ 画布边长）。
///
/// 之后在 CPU 侧从中间裁出 `side × side`，等价于 CSS `object-fit: cover`
/// （`chatPhoto.animation` 本身是正方形，这条只防非方形 / 带边距的素材被拉伸）。
fn cover_scale(src_w: i32, src_h: i32, side: u32) -> (u32, u32) {
    let short = src_w.min(src_h).max(1) as u64;
    let scale = |value: i32| {
        let scaled = (value.max(1) as u64 * side as u64).div_ceil(short);
        scaled.clamp(side as u64, u32::MAX as u64) as u32
    };
    (scale(src_w), scale(src_h))
}

fn send_packet(
    session: &mut Session,
    side: u32,
    time_base: sys::AVRational,
    raw: &mut RawFrames,
) -> bool {
    let mut sent = unsafe { sys::avcodec_send_packet(session.codec, session.packet) };
    if sent == sys::AVERROR(sys::EAGAIN) {
        if !receive_frames(session, side, time_base, raw) {
            return false;
        }
        sent = unsafe { sys::avcodec_send_packet(session.codec, session.packet) };
    }
    if sent < 0 {
        if sent != sys::AVERROR_EOF {
            trace(&format!("avcodec_send_packet {sent}"));
        }
        return false;
    }
    receive_frames(session, side, time_base, raw)
}

fn receive_frames(
    session: &mut Session,
    side: u32,
    time_base: sys::AVRational,
    raw: &mut RawFrames,
) -> bool {
    loop {
        let received = unsafe { sys::avcodec_receive_frame(session.codec, session.frame) };
        if received == sys::AVERROR(sys::EAGAIN) || received == sys::AVERROR_EOF {
            return true;
        }
        if received < 0 {
            trace(&format!("avcodec_receive_frame {received}"));
            return false;
        }
        let converted = convert_frame(session, side, time_base, raw);
        unsafe { sys::av_frame_unref(session.frame) };
        if !converted {
            return false;
        }
        if raw.pts_ms.len() >= MAX_FRAMES {
            return true;
        }
    }
}

/// 硬解帧在显存里时先下载到系统内存；下载缓冲 `session.sw_frame` 由本会话独占。
///
/// 与 `ffmpeg_player.rs::VideoDecoder::ensure_software_frame` 同一模式：硬解协商出的
/// hw_frames_ctx 非空的帧不能直接喂给 sws_scale（会报「不支持该像素格式」类错误），
/// 必须先 av_hwframe_transfer_data 转成系统内存里的软件帧。
fn ensure_software_frame(
    session: &mut Session,
    frame: *mut sys::AVFrame,
) -> Result<*mut sys::AVFrame, String> {
    if frame.is_null() {
        return Err("解码帧为空".to_string());
    }
    if session.hardware && unsafe { !(*frame).hw_frames_ctx.is_null() } {
        if session.sw_frame.is_null() {
            return Err("硬解帧下载缓冲未分配".to_string());
        }
        unsafe {
            sys::av_frame_unref(session.sw_frame);
            let rc = sys::av_hwframe_transfer_data(session.sw_frame, frame, 0);
            if rc < 0 {
                return Err(format!(
                    "硬解帧下载失败：{}",
                    ffmpeg_decoder::error_text(rc)
                ));
            }
        }
        return Ok(session.sw_frame);
    }
    Ok(frame)
}

/// 一帧 AVFrame → 缩放到 `side × side` 的 RGBA（等比 cover 裁切，不拉伸）。
fn convert_frame(
    session: &mut Session,
    side: u32,
    time_base: sys::AVRational,
    raw: &mut RawFrames,
) -> bool {
    let frame = session.frame;
    let (src_w, src_h) = unsafe { ((*frame).width, (*frame).height) };
    if src_w <= 0 || src_h <= 0 {
        return false;
    }
    let scale_source = match ensure_software_frame(session, frame) {
        Ok(f) => f,
        Err(reason) => {
            trace(&reason);
            return false;
        }
    };
    let (scaled_w, scaled_h) = *session
        .scale
        .get_or_insert_with(|| cover_scale(src_w, src_h, side));
    let scaled =
        match ffmpeg_decoder::frame_to_rgba(scale_source, &mut session.sws, scaled_w, scaled_h) {
            Ok(pixels) => pixels,
            Err(reason) => {
                trace(&reason);
                return false;
            }
        };
    // 中间裁出正方形：等比缩放的短边已等于 side，两个方向上多出来的部分居中丢掉。
    let left = (scaled_w as usize - side as usize) / 2;
    let top = (scaled_h as usize - side as usize) / 2;
    let stride = scaled_w as usize * 4;
    let frame_bytes = (side as usize)
        .saturating_mul(side as usize)
        .saturating_mul(4);
    let base = raw.rgba.len();
    raw.rgba.resize(base + frame_bytes, 0);
    let destination = &mut raw.rgba[base..base + frame_bytes];
    let row_bytes = side as usize * 4;
    for y in 0..side as usize {
        let src_at = (top + y) * stride + left * 4;
        let dst_at = y * row_bytes;
        destination[dst_at..dst_at + row_bytes]
            .copy_from_slice(&scaled[src_at..src_at + row_bytes]);
    }
    let pts = unsafe { (*frame).pts };
    let pts_ms = pts_to_ms(pts, time_base)
        .unwrap_or_else(|| raw.pts_ms.last().copied().unwrap_or(0) + FALLBACK_FRAME_MS);
    let duration = unsafe { (*frame).duration };
    let explicit_ms = if duration > 0 {
        pts_to_ms(duration, time_base).unwrap_or(0)
    } else {
        0
    };
    raw.pts_ms.push(pts_ms);
    raw.explicit_ms.push(explicit_ms);
    true
}

/// 时间基里的刻度 → 毫秒；无效 pts / 时间基返回 None。
fn pts_to_ms(value: i64, time_base: sys::AVRational) -> Option<i64> {
    if value < 0 || time_base.den <= 0 || time_base.num <= 0 {
        return None;
    }
    let numerator = i128::from(value) * i128::from(time_base.num) * 1000;
    Some((numerator / i128::from(time_base.den)) as i64)
}

/// 每帧显示时长：优先用相邻帧的 pts 差（整段总时长不累积舍入误差），没有下一帧
/// 或 pts 推不出来时用解码器给的 duration；最后一帧沿用上一帧间隔，全都没有时按
/// [FALLBACK_FRAME_MS]。
fn frame_durations(raw: &RawFrames) -> Vec<u16> {
    let count = raw.pts_ms.len();
    let mut durations = Vec::with_capacity(count);
    for index in 0..count {
        let mut ms = raw
            .pts_ms
            .get(index + 1)
            .map(|next| next.saturating_sub(raw.pts_ms[index]))
            .filter(|ms| *ms > 0)
            .unwrap_or(0);
        if ms <= 0 {
            ms = raw.explicit_ms.get(index).copied().unwrap_or(0);
        }
        if ms <= 0 && index > 0 {
            ms = raw.pts_ms[index].saturating_sub(raw.pts_ms[index - 1]);
        }
        if ms <= 0 {
            ms = FALLBACK_FRAME_MS;
        }
        durations.push(ms.clamp(1, i64::from(u16::MAX)) as u16);
    }
    durations
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_use_pts_gaps_to_avoid_rounding_drift() {
        let raw = RawFrames {
            pts_ms: vec![0, 41, 83, 125],
            explicit_ms: vec![41, 41, 41, 41],
            ..Default::default()
        };
        assert_eq!(frame_durations(&raw), vec![41, 42, 42, 41]);
    }
}
