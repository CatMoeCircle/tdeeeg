//! 进程内 FFmpeg 解码 WebM 视频贴纸。
//!
//! Windows 走 `ffmpeg-sys-next` 链接的共享 DLL（avcodec 等），其它平台走静态库；
//! 不需要也不启动外部 `ffmpeg.exe`。这里直接走 libavformat + libavcodec +
//! libswscale，把整段短贴纸解成 RGBA 帧，再交给 [`super::sticker_frames`]
//! 排进图集、按时间轴循环播放。
//!
//! **必须使用 `libvpx-vp9` 解码器**：Telegram 视频贴纸的透明通道放在 VP9 帧的
//! BlockAdditional 里，FFmpeg 原生 `vp9` 解码器只输出 I420（alpha 全丢），
//! 只有 libvpx 解得出 YUVA420P。没有把 libvpx 编进 FFmpeg 时 [`available`]
//! 返回 false，调用方继续停在 TDLib 的缩略图（不画不透明方块）。
//!
//! 这个模块不直接画 UI，也不持有全局运行时：每次解码都在贴纸图集的解码线程里
//! 创建临时 FFmpeg 上下文，返回后由 [`super::sticker_frames`] 的图集预算管理内存。

use std::ffi::{c_int, CString};
use std::path::Path;
use std::ptr;
use std::sync::OnceLock;

use ffmpeg_sys_next as sys;

/// FFmpeg 9.x 的 SWS_BILINEAR（bindgen 不导出 SwsFlags 枚举成员）。
const SWS_BILINEAR: c_int = 2;
/// 解码画布上限自保：合法贴纸画布由 `sticker_frames::canvas_side` 限制在 256，
/// 这里只防调用方传入异常尺寸导致巨量分配。
const MAX_SIDE: u32 = 512;
/// 单张 WebM 贴纸的帧数上限（正常样本 0~3 秒、几十帧；防止坏文件无限出帧）。
const MAX_FRAMES: usize = 600;

/// 进程内解码出的一段 RGBA 帧序列。
#[derive(Debug)]
pub struct DecodedFrames {
    /// 每帧 `side * side * 4` 字节，紧挨着排列。
    pub rgba: Vec<u8>,
    /// 与 `rgba` 一一对应的帧时长（毫秒）。
    pub durations_ms: Vec<u16>,
}

/// 当前 FFmpeg 构建里有没有带透明通道的 VP9 解码器（`libvpx-vp9`）。
///
/// 结果只探测一次：`avcodec_find_decoder_by_name` 只是查静态解码器表，不创建上下文。
pub fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let name = b"libvpx-vp9\0";
        let decoder =
            unsafe { sys::avcodec_find_decoder_by_name(name.as_ptr() as *const std::ffi::c_char) };
        !decoder.is_null()
    })
}

/// 用进程内 FFmpeg 把整段 WebM 贴纸解成 `side x side` 的 RGBA 帧。
///
/// 失败（没有 libvpx、不是视频、没有可解码帧）返回 None；调用方按图集解码失败处理。
pub fn decode(path: &Path, side: u32) -> Option<DecodedFrames> {
    if side == 0 || side > MAX_SIDE || !available() {
        return None;
    }
    let c_path = CString::new(path.to_string_lossy().as_bytes()).ok()?;
    let mut session = Session::default();

    let mut format: *mut sys::AVFormatContext = ptr::null_mut();
    let opened = unsafe {
        sys::avformat_open_input(
            &mut format,
            c_path.as_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if opened < 0 {
        if !format.is_null() {
            unsafe { sys::avformat_close_input(&mut format) };
        }
        trace(&format!("{opened}"));
        return None;
    }
    session.format = format;
    if unsafe { sys::avformat_find_stream_info(session.format, ptr::null_mut()) } < 0 {
        trace("avformat_find_stream_info");
        return None;
    }

    let stream = find_video_stream(session.format)?;
    let time_base = unsafe { (*stream).time_base };
    let codec_name = b"libvpx-vp9\0";
    let codec = unsafe {
        sys::avcodec_find_decoder_by_name(codec_name.as_ptr() as *const std::ffi::c_char)
    };
    if codec.is_null() {
        return None;
    }
    let codec_ctx = unsafe { sys::avcodec_alloc_context3(codec) };
    if codec_ctx.is_null() {
        return None;
    }
    session.codec = codec_ctx;
    if unsafe { sys::avcodec_parameters_to_context(session.codec, (*stream).codecpar) } < 0 {
        trace("avcodec_parameters_to_context");
        return None;
    }
    unsafe {
        (*session.codec).pkt_timebase = time_base;
        // 每格解码只跑在贴纸解码线程里，限制单路线程数，避免多格同时解码抢满核。
        (*session.codec).thread_count = 1;
    }
    if unsafe { sys::avcodec_open2(session.codec, codec, ptr::null_mut()) } < 0 {
        trace("avcodec_open2 libvpx-vp9");
        return None;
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
        if unsafe { (*session.packet).stream_index } == stream_index {
            if !send_packet(&mut session, side, time_base, &mut raw) {
                break;
            }
        }
        unsafe { sys::av_packet_unref(session.packet) };
        if raw.pts_ms.len() >= MAX_FRAMES {
            break;
        }
    }
    // 冲刷解码器里延迟输出的帧（VP9 有参考帧缓冲，不 flush 会少最后几帧）。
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
        eprintln!("[sticker-inprocess] 解码失败：{what}");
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
        if unsafe { (*params).codec_type } == sys::AVMediaType::AVMEDIA_TYPE_VIDEO
            && unsafe { (*params).codec_id } == sys::AVCodecID::AV_CODEC_ID_VP9
        {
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
    sws: *mut sys::SwsContext,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            format: ptr::null_mut(),
            codec: ptr::null_mut(),
            packet: ptr::null_mut(),
            frame: ptr::null_mut(),
            sws: ptr::null_mut(),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            if !self.sws.is_null() {
                sys::sws_freeContext(self.sws);
            }
            if !self.frame.is_null() {
                sys::av_frame_free(&mut self.frame);
            }
            if !self.packet.is_null() {
                sys::av_packet_free(&mut self.packet);
            }
            if !self.codec.is_null() {
                sys::avcodec_free_context(&mut self.codec);
            }
            if !self.format.is_null() {
                sys::avformat_close_input(&mut self.format);
            }
        }
    }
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

/// 一帧 AVFrame → 缩放到 `side x side` 的 RGBA（带 alpha，布局与旧外部 ffmpeg 的
/// `scale=S:S,format=rgba,rawvideo` 输出一致，图集打包逻辑不需要区分平台）。
fn convert_frame(
    session: &mut Session,
    side: u32,
    time_base: sys::AVRational,
    raw: &mut RawFrames,
) -> bool {
    let frame = session.frame;
    let (src_w, src_h, src_format) = unsafe { ((*frame).width, (*frame).height, (*frame).format) };
    if src_w <= 0 || src_h <= 0 || src_format < 0 {
        return false;
    }
    if session.sws.is_null() {
        session.sws = unsafe {
            sys::sws_getContext(
                src_w,
                src_h,
                std::mem::transmute::<c_int, sys::AVPixelFormat>(src_format),
                side as c_int,
                side as c_int,
                sys::AVPixelFormat::AV_PIX_FMT_RGBA,
                SWS_BILINEAR,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        if session.sws.is_null() {
            trace("sws_getContext");
            return false;
        }
    }
    let frame_bytes = (side as usize)
        .saturating_mul(side as usize)
        .saturating_mul(4);
    let base = raw.rgba.len();
    raw.rgba.resize(base + frame_bytes, 0);
    let destination = &mut raw.rgba[base..base + frame_bytes];
    let mut dst_data: [*mut u8; 4] = [ptr::null_mut(); 4];
    let mut dst_linesize: [c_int; 4] = [0; 4];
    dst_data[0] = destination.as_mut_ptr();
    dst_linesize[0] = (side as usize * 4) as c_int;
    let scaled = unsafe {
        sys::sws_scale(
            session.sws,
            (*frame).data.as_ptr() as *const *const u8,
            (*frame).linesize.as_ptr(),
            0,
            src_h,
            dst_data.as_mut_ptr(),
            dst_linesize.as_mut_ptr(),
        )
    };
    if scaled <= 0 {
        raw.rgba.truncate(base);
        trace("sws_scale");
        return false;
    }
    let pts = unsafe { (*frame).pts };
    let pts_ms = pts_to_ms(pts, time_base)
        .unwrap_or_else(|| raw.pts_ms.last().copied().unwrap_or(0).saturating_add(40));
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

/// 每帧显示时长：优先用解码器给的 duration，没有就用相邻帧的 pts 差，最后一帧沿用
/// 上一帧间隔（单帧贴纸兜底 40ms）。与旧外部 ffmpeg `showinfo` 的 duration_time 等价。
fn frame_durations(raw: &RawFrames) -> Vec<u16> {
    let count = raw.pts_ms.len();
    let mut durations = Vec::with_capacity(count);
    for index in 0..count {
        let mut ms = raw.explicit_ms.get(index).copied().unwrap_or(0);
        if ms <= 0 {
            if let Some(next) = raw.pts_ms.get(index + 1) {
                ms = next.saturating_sub(raw.pts_ms[index]);
            }
        }
        if ms <= 0 && index > 0 {
            ms = raw.pts_ms[index].saturating_sub(raw.pts_ms[index - 1]);
        }
        if ms <= 0 {
            ms = 40;
        }
        durations.push(ms.clamp(1, i64::from(u16::MAX)) as u16);
    }
    durations
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pts_converts_to_milliseconds_and_rejects_invalid_values() {
        let tb = sys::AVRational { num: 1, den: 1000 };
        assert_eq!(pts_to_ms(40, tb), Some(40));
        assert_eq!(pts_to_ms(-1, tb), None);
        assert_eq!(pts_to_ms(1, sys::AVRational { num: 1, den: 0 }), None);
    }

    #[test]
    fn missing_frame_durations_use_pts_steps_and_keep_total_length() {
        let raw = RawFrames {
            rgba: Vec::new(),
            pts_ms: vec![0, 40, 100],
            explicit_ms: vec![0, 0, 0],
        };
        assert_eq!(frame_durations(&raw), vec![40, 60, 60]);
    }

    #[test]
    fn explicit_frame_duration_wins() {
        let raw = RawFrames {
            rgba: Vec::new(),
            pts_ms: vec![0, 40],
            explicit_ms: vec![33, 50],
        };
        assert_eq!(frame_durations(&raw), vec![33, 50]);
    }
}
