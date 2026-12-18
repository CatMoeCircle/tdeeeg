//! FFmpeg 解码核心（纯 FFI）：解封装 → 选流 → 解码 → RGBA。
//!
//! 为什么直接用 `ffmpeg-sys-next` 而不是 `ffmpeg-next`：本机 FFmpeg 是 7.x 的 git 快照
//! （含 `AV_CODEC_ID_DNXUC` 等新枚举），而 `ffmpeg-next` 的所有发布版都用穷尽 `match` 映射
//! 枚举，遇到更新的头文件直接编译失败。`ffmpeg-sys-next` 由 bindgen 生成、不做枚举穷尽匹配，
//! 能配任意版本的 FFmpeg。
//!
//! 三平台共用这份代码：
//! - 硬解靠 `avcodec_find_decoder_by_name("h264_d3d11va" / "h264_vaapi" / "h264_mediacodec")`，
//!   找不到就换下一个候选，最后退回软解（"h264"），软解永远可用。
//! - MKV 多音轨 / 字幕轨直接读 `AVFormatContext.streams` 的 `AVStream.metadata`。
//!
//! 本模块只做「无状态 FFI 动作」：谁持有 `AVCodecContext` / `SwsContext` 由调用方决定，
//! 释放函数（`close_decoder` / `free_sws`）成对提供，播放器状态机见同目录的播放适配层。

use std::ffi::{c_char, c_int, CStr, CString};
use std::ptr;

use ffmpeg_sys_next as sys;

use super::hdr::{Gamut, HdrInfo, Transfer};

/// swscale 的双线性插值标志。
///
/// FFmpeg 9.x 把 `SWS_BILINEAR` 从宏改成了 `enum SwsFlags` 的成员，bindgen 不再为它
/// 生成同名常量，所以这里直接写数值（`1 << 1`，见 libswscale/swscale.h），
/// 免得为一个小标志去猜 bindgen 的命名规则。
pub const SWS_BILINEAR: std::ffi::c_int = 1 << 1;

/// 一条可选轨道（音轨 / 字幕轨）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInfo {
    /// 在 `AVFormatContext.streams` 里的索引（`av_read_frame` 的 packet 用这个比对）。
    pub stream_index: usize,
    /// 同类型内的 0 基序号（与 UI 的 `sound_index` / 字幕序号一致）。
    pub ordinal: usize,
    /// 展示标签：metadata title > language > 兜底（"音轨 N" / "字幕 N"）。
    pub label: String,
    /// ISO 639 语言码（`und` 视为未知，给 `None`）。
    pub language: Option<String>,
}

/// 已打开的容器（解封装器）。
pub struct Demuxer {
    ctx: *mut sys::AVFormatContext,
    video_stream: Option<usize>,
    audio_tracks: Vec<TrackInfo>,
    subtitle_tracks: Vec<TrackInfo>,
}

// `Demuxer` 独占一个 `AVFormatContext`，没有共享的内部可变状态；跨线程移动是安全的，
// 但同一实例不能被两个线程同时使用（FFmpeg 的 ctx 本身不可重入），所以只实现 Send 不实现 Sync。
unsafe impl Send for Demuxer {}

impl Drop for Demuxer {
    fn drop(&mut self) {
        unsafe {
            if !self.ctx.is_null() {
                sys::avformat_close_input(&mut self.ctx);
                self.ctx = ptr::null_mut();
            }
        }
    }
}

impl Demuxer {
    /// 打开本地文件或网络 URL（http/https/rtmp 都由 FFmpeg 内部协议层处理）。
    ///
    /// 网络源给足缓冲并开重连：移动网络下远端 MKV 很容易 underrun。
    pub fn open(url: &str) -> Result<Self, String> {
        if url.is_empty() {
            return Err("URL 为空".to_string());
        }
        let c_url = CString::new(url).map_err(|_| "URL 含 NUL 字节".to_string())?;

        // 幂等，重复调用没有副作用；会让 libavformat 加载网络协议。
        unsafe {
            sys::avformat_network_init();
        }

        let mut options: *mut sys::AVDictionary = ptr::null_mut();
        for (key, value) in [
            ("buffer_size", "8388608"),
            ("reconnect", "1"),
            ("reconnect_streamed", "1"),
            ("reconnect_delay_max", "4"),
            // 本地文件也允许这些选项；未知选项由 avformat_open_input 忽略，不会因为网络参数失败。
            ("rw_timeout", "15000000"),
        ] {
            if let (Ok(k), Ok(v)) = (CString::new(key), CString::new(value)) {
                unsafe {
                    sys::av_dict_set(&mut options, k.as_ptr(), v.as_ptr(), 0);
                }
            }
        }

        let mut ctx: *mut sys::AVFormatContext = ptr::null_mut();
        let opened = unsafe {
            sys::avformat_open_input(&mut ctx, c_url.as_ptr(), ptr::null(), &mut options)
        };
        // 打开后 options 里剩下的是没被消费的键，必须释放。
        unsafe {
            sys::av_dict_free(&mut options);
        }
        if opened < 0 || ctx.is_null() {
            if !ctx.is_null() {
                unsafe { sys::avformat_close_input(&mut ctx) };
            }
            return Err(format!("打开 {url} 失败：{}", error_text(opened)));
        }

        // 读流信息：MKV 的音轨标题、H.264 的 SPS/PPS 都要这一步才补齐。
        let stream_info = unsafe { sys::avformat_find_stream_info(ctx, ptr::null_mut()) };
        if stream_info < 0 {
            unsafe { sys::avformat_close_input(&mut ctx) };
            return Err(format!(
                "读取 {url} 的流信息失败：{}",
                error_text(stream_info)
            ));
        }

        let mut demuxer = Self {
            ctx,
            video_stream: None,
            audio_tracks: Vec::new(),
            subtitle_tracks: Vec::new(),
        };
        demuxer.scan_streams();
        Ok(demuxer)
    }

    /// 一次性扫出视频主轨、音轨、字幕轨。
    fn scan_streams(&mut self) {
        let count = unsafe { (*self.ctx).nb_streams } as usize;
        for index in 0..count {
            let stream = unsafe { *(*self.ctx).streams.add(index) };
            if stream.is_null() {
                continue;
            }
            let codecpar = unsafe { (*stream).codecpar };
            if codecpar.is_null() {
                continue;
            }

            match unsafe { (*codecpar).codec_type } {
                sys::AVMediaType::AVMEDIA_TYPE_VIDEO => {
                    // 跳过封面图（attached_pic），否则纯音频文件会把封面当成视频轨。
                    let attached_pic =
                        unsafe { (*stream).disposition } & sys::AV_DISPOSITION_ATTACHED_PIC != 0;
                    if !attached_pic && self.video_stream.is_none() {
                        self.video_stream = Some(index);
                    }
                }
                sys::AVMediaType::AVMEDIA_TYPE_AUDIO => {
                    let ordinal = self.audio_tracks.len();
                    self.audio_tracks.push(TrackInfo {
                        stream_index: index,
                        ordinal,
                        label: stream_label(stream, "音轨", ordinal),
                        language: stream_language(stream),
                    });
                }
                sys::AVMediaType::AVMEDIA_TYPE_SUBTITLE => {
                    let ordinal = self.subtitle_tracks.len();
                    self.subtitle_tracks.push(TrackInfo {
                        stream_index: index,
                        ordinal,
                        label: stream_label(stream, "字幕", ordinal),
                        language: stream_language(stream),
                    });
                }
                _ => {}
            }
        }
    }

    /// 主视频流索引；纯音频文件为 `None`。
    pub fn video_stream_index(&self) -> Option<usize> {
        self.video_stream
    }

    pub fn audio_tracks(&self) -> &[TrackInfo] {
        &self.audio_tracks
    }

    pub fn subtitle_tracks(&self) -> &[TrackInfo] {
        &self.subtitle_tracks
    }

    /// 容器总时长（毫秒）。直播 / 流式源可能为 0。
    pub fn duration_ms(&self) -> i64 {
        let micros = unsafe { (*self.ctx).duration };
        if micros <= 0 {
            return 0;
        }
        // AV_TIME_BASE = 1_000_000（微秒）。
        micros / 1000
    }

    /// 指定流的编码参数（给 `open_decoder` 用）。
    pub fn stream_parameters(&self, index: usize) -> Option<*mut sys::AVCodecParameters> {
        let count = unsafe { (*self.ctx).nb_streams } as usize;
        if index >= count {
            return None;
        }
        let stream = unsafe { *(*self.ctx).streams.add(index) };
        if stream.is_null() {
            return None;
        }
        let codecpar = unsafe { (*stream).codecpar };
        if codecpar.is_null() {
            None
        } else {
            Some(codecpar)
        }
    }

    /// 指定流的时基（pts × time_base = 秒）。
    pub fn stream_time_base(&self, index: usize) -> Option<sys::AVRational> {
        let count = unsafe { (*self.ctx).nb_streams } as usize;
        if index >= count {
            return None;
        }
        let stream = unsafe { *(*self.ctx).streams.add(index) };
        if stream.is_null() {
            None
        } else {
            Some(unsafe { (*stream).time_base })
        }
    }

    /// 读下一个包。返回 `false` 表示到结尾（或读取出错，调用方可配合 `av_read_frame` 错误码判断）。
    pub fn next_packet(&mut self, packet: *mut sys::AVPacket) -> bool {
        if self.ctx.is_null() || packet.is_null() {
            return false;
        }
        unsafe { sys::av_read_frame(self.ctx, packet) >= 0 }
    }

    /// 跳到 `position_ms`（毫秒，容器全局时间基）。成功返回 true。
    pub fn seek_ms(&mut self, position_ms: i64) -> bool {
        if self.ctx.is_null() || position_ms < 0 {
            return false;
        }
        let timestamp = position_ms.saturating_mul(sys::AV_TIME_BASE as i64 / 1000);
        // 先找关键帧再往后解码，AVSEEK_FLAG_BACKWARD 让 ffmpeg 落在目标之前的关键帧上。
        unsafe {
            sys::av_seek_frame(
                self.ctx,
                -1,
                timestamp,
                sys::AVSEEK_FLAG_BACKWARD,
            ) >= 0
        }
    }

    /// 底层 `AVFormatContext`（只读用途：读 packet、查 metadata）。
    pub fn context(&self) -> *mut sys::AVFormatContext {
        self.ctx
    }
}

/// 取流的 metadata 值。
fn metadata_value(stream: *mut sys::AVStream, key: &str) -> Option<String> {
    let c_key = CString::new(key).ok()?;
    unsafe {
        let entry = sys::av_dict_get(
            (*stream).metadata,
            c_key.as_ptr(),
            ptr::null(),
            sys::AV_DICT_IGNORE_SUFFIX,
        );
        if entry.is_null() || (*entry).value.is_null() {
            return None;
        }
        let value = CStr::from_ptr((*entry).value).to_string_lossy().trim().to_string();
        if value.is_empty() {
            None
        } else {
            Some(value)
        }
    }
}

/// 语言码；`und`（未定义）与空值都当作未知。
fn stream_language(stream: *mut sys::AVStream) -> Option<String> {
    let value = metadata_value(stream, "language")?;
    if value.eq_ignore_ascii_case("und") || value.eq_ignore_ascii_case("unknown") {
        None
    } else {
        Some(value)
    }
}

/// 轨道标签：metadata title > language > 「音轨 N」/「字幕 N」兜底。
fn stream_label(stream: *mut sys::AVStream, kind: &str, ordinal: usize) -> String {
    if let Some(title) = metadata_value(stream, "title") {
        return title;
    }
    if let Some(language) = stream_language(stream) {
        return language;
    }
    format!("{kind} {}", ordinal + 1)
}

/// AVERROR 码转可读文本（libavutil 的 `av_strerror`）。
pub fn error_text(code: c_int) -> String {
    let mut buffer = [0 as c_char; 256];
    let written = unsafe { sys::av_strerror(code, buffer.as_mut_ptr(), buffer.len()) };
    if written < 0 {
        return format!("未知错误（{code}）");
    }
    unsafe { CStr::from_ptr(buffer.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

/// 本平台硬解解码器的名字后缀（拼成 `<codec>_<suffix>`）。
///
/// Windows 的 D3D11VA / VAAPI 走「普通解码器 + `hw_device_ctx`」路线，不在这里列；
/// Android 的 MediaCodec 是独立解码器（`h264_mediacodec`），必须按名字找，
/// 因为普通 `h264` 根本没有 `HW_DEVICE_CTX` 硬件配置。
#[cfg(target_os = "android")]
fn hardware_decoder_suffix() -> Option<&'static str> {
    // Android 的 MediaCodec 是**独立解码器**（`h264_mediacodec` / `hevc_mediacodec`），
    // 必须按名字找。普通 `h264` 没有 `HW_DEVICE_CTX` 硬件配置，拿它配 hw_frames_ctx
    // 只会得到「解码器没有 HW_DEVICE_CTX 硬解配置」。
    Some("mediacodec")
}

#[cfg(not(target_os = "android"))]
fn hardware_decoder_suffix() -> Option<&'static str> {
    None
}
/// 软解时应该用的解码器名。
///
/// 大部分编码软解名与基础名相同，但 AV1 是例外：内置 `av1` 解码器只做硬件解码，
/// 驱动不支持时送包不报错却一帧都出不来；真正的软解必须用 `libdav1d`。
pub fn software_decoder_name(codec_id: sys::AVCodecID) -> Option<&'static str> {
    if codec_id == sys::AVCodecID::AV_CODEC_ID_AV1 {
        return Some("libdav1d");
    }
    base_decoder_name(codec_id)
}

/// 编码 ID 对应的软解名；不在白名单里的编码走 `avcodec_find_decoder` 兜底。
///
/// 用 `if/else` 而不是 `match`：`AVCodecID` 由 bindgen 从本机头文件生成，
/// 全量变体随 FFmpeg 版本变化，穷尽 `match` 正是 `ffmpeg-next` 编译不过的原因。
pub fn base_decoder_name(codec_id: sys::AVCodecID) -> Option<&'static str> {
    if codec_id == sys::AVCodecID::AV_CODEC_ID_H264 {
        Some("h264")
    } else if codec_id == sys::AVCodecID::AV_CODEC_ID_HEVC {
        Some("hevc")
    } else if codec_id == sys::AVCodecID::AV_CODEC_ID_AV1 {
        // base 名给硬解候选用："av1" 走 MediaCodec / D3D11 的 AV1 硬解；
        // 软解候选在下面单独换成 libdav1d（内置 "av1" 只做硬解，驱动不支持时一帧都出不来）。
        Some("av1")
    } else if codec_id == sys::AVCodecID::AV_CODEC_ID_VP8 {
        Some("vp8")
    } else if codec_id == sys::AVCodecID::AV_CODEC_ID_VP9 {
        Some("vp9")
    } else if codec_id == sys::AVCodecID::AV_CODEC_ID_MPEG4 {
        Some("mpeg4")
    } else if codec_id == sys::AVCodecID::AV_CODEC_ID_MPEG2VIDEO {
        Some("mpeg2video")
    } else if codec_id == sys::AVCodecID::AV_CODEC_ID_H263
        || codec_id == sys::AVCodecID::AV_CODEC_ID_H263P
        || codec_id == sys::AVCodecID::AV_CODEC_ID_H263I
    {
        Some("h263")
    } else if codec_id == sys::AVCodecID::AV_CODEC_ID_VC1 {
        Some("vc1")
    } else if codec_id == sys::AVCodecID::AV_CODEC_ID_THEORA {
        Some("theora")
    } else {
        None
    }
}

/// 给解码器上下文挂上硬件设备，返回设备上下文句柄（由 `release_hw_device` 释放）。
///
/// 各家 API 不一样，按平台挑设备类型：
/// - Windows：D3D11VA（覆盖 d3d11va / d3d12va / dxva2 / qsv 这几种解码器的共同底座最稳）
/// - Linux：VAAPI（需要运行时有可用 VAAPI 设备，建不出来就退回软解）
/// - Android：MediaCodec（`AV_HWDEVICE_TYPE_MEDIACODEC`）
/// - macOS：VideoToolbox
///
/// 设备建不出来直接返回 Err，调用方把这个硬解候选判为不可用 —— 软解永远排最后，一定能兜住。
///
/// `surface` 非空时（Android 直出）让 MediaCodec 解到 Surface：帧是 AV_PIX_FMT_MEDIACODEC，
/// 由视频线程 release 给 SurfaceTexture 上屏，全程不回到 CPU。
fn attach_hw_device(
    context: *mut sys::AVCodecContext,
    surface: *mut std::ffi::c_void,
) -> Result<*mut sys::AVBufferRef, String> {
    let device_type = hardware_device_type()?;
    let mut device: *mut sys::AVBufferRef = ptr::null_mut();

    #[cfg(target_os = "android")]
    if !surface.is_null() {
        let device = attach_mediacodec_surface_device(surface)?;
        unsafe {
            (*context).hw_device_ctx = sys::av_buffer_ref(device);
        }
        return Ok(device);
    }
    #[cfg(not(target_os = "android"))]
    let _ = surface;

    // **不要**给 MediaCodec 设 `create_window=1`。
    //
    // FFmpeg 的两条输出路径（libavcodec/mediacodecdec_common.c）：
    // - 有 surface → `mediacodec_wrap_hw_buffer`，帧是 GPU 侧的 `AV_PIX_FMT_MEDIACODEC`，
    //   只能用 `av_hwframe_transfer_data` 之外的方式取（要走 Surface 回读），我们没实现；
    // - 没有 surface → `ff_AMediaCodec_getOutputBuffer`，帧直接是**系统内存里的 YUV**，
    //   `sws_scale` 能直接转 RGBA。
    //
    // 实测：设了 create_window 后日志变成 `Using surface 0xb4...`，硬解器 start 成功但
    // 一帧都取不到（画面全黑）。不设 surface 反而立刻能出帧。
    let created = unsafe {
        sys::av_hwdevice_ctx_create(&mut device, device_type, ptr::null(), ptr::null_mut(), 0)
    };
    if created < 0 || device.is_null() {
        return Err(format!("创建硬解设备失败：{}", error_text(created)));
    }
    unsafe {
        (*context).hw_device_ctx = sys::av_buffer_ref(device);
    }
    Ok(device)
}

/// Android 直出：建一个带 ANativeWindow 的 MediaCodec 设备上下文。
///
/// FFmpeg 的 ndk_codec 分支会把这个 window 直接交给 AMediaCodec_configure（见
/// libavcodec/mediacodec_wrapper.c），解码输出进 BufferQueue，不再走 CPU 拷贝。
#[cfg(target_os = "android")]
fn attach_mediacodec_surface_device(
    surface: *mut std::ffi::c_void,
) -> Result<*mut sys::AVBufferRef, String> {
    unsafe {
        let device =
            sys::av_hwdevice_ctx_alloc(sys::AVHWDeviceType::AV_HWDEVICE_TYPE_MEDIACODEC);
        if device.is_null() {
            return Err("分配 MediaCodec 设备上下文失败".to_string());
        }
        let hw = (*device).data as *mut sys::AVHWDeviceContext;
        if hw.is_null() {
            let mut owned = device;
            sys::av_buffer_unref(&mut owned);
            return Err("MediaCodec 设备上下文为空".to_string());
        }
        let codec = (*hw).hwctx as *mut sys::AVMediaCodecDeviceContext;
        if codec.is_null() {
            let mut owned = device;
            sys::av_buffer_unref(&mut owned);
            return Err("MediaCodec 设备私有上下文为空".to_string());
        }
        (*codec).surface = ptr::null_mut();
        (*codec).native_window = surface;
        (*codec).create_window = 0;
        let created = sys::av_hwdevice_ctx_init(device);
        if created < 0 {
            let mut owned = device;
            sys::av_buffer_unref(&mut owned);
            return Err(format!(
                "初始化 MediaCodec 设备失败：{}",
                error_text(created)
            ));
        }
        Ok(device)
    }
}

/// 释放 `attach_hw_device` 建出来的设备上下文。
fn release_hw_device(device: *mut sys::AVBufferRef) {
    if !device.is_null() {
        let mut owned = device;
        unsafe { sys::av_buffer_unref(&mut owned) };
    }
}

/// 从流 / 解码器上下文的色彩标签判断是否 HDR，并选出对应的转换方式。
///
/// MediaCodec 可能在 `avcodec_open2` 期间才从输出 MediaFormat 补齐 `color_trc` /
/// `color_primaries`，所以 stream 与 decoder 两处都要读，调用方优先用解码器给出的 HDR 标签。
fn hdr_from_tags(
    trc: sys::AVColorTransferCharacteristic,
    primaries: sys::AVColorPrimaries,
) -> HdrInfo {
    use sys::AVColorPrimaries as Pri;
    use sys::AVColorTransferCharacteristic as Trc;
    let transfer = if trc == Trc::AVCOL_TRC_SMPTE2084 {
        Some(Transfer::Pq)
    } else if trc == Trc::AVCOL_TRC_ARIB_STD_B67 {
        Some(Transfer::Hlg)
    } else {
        None
    };
    let Some(_) = transfer else {
        return HdrInfo::SDR;
    };
    // PQ / HLG 的消费级母版基本都是 BT.2020；未标色域或标了其它广色域时按 BT.2020
    // 转换，明确标 BT.709 的窄色域流才跳过矩阵。SDR 流（包括 BT.2020+SDR）保持原样直通。
    let gamut = if primaries == Pri::AVCOL_PRI_BT709 {
        Gamut::Bt709
    } else {
        Gamut::Bt2020
    };
    HdrInfo {
        transfer,
        gamut,
    }
}

pub fn stream_hdr_info(params: *const sys::AVCodecParameters) -> HdrInfo {
    if params.is_null() {
        return HdrInfo::SDR;
    }
    unsafe { hdr_from_tags((*params).color_trc, (*params).color_primaries) }
}

pub fn decoder_hdr_info(context: *const sys::AVCodecContext) -> HdrInfo {
    if context.is_null() {
        return HdrInfo::SDR;
    }
    unsafe { hdr_from_tags((*context).color_trc, (*context).color_primaries) }
}

/// 本平台首选硬件设备类型。
///
/// 按平台各定义一个函数体（而不是在一个函数里用 `#[cfg]` 分语句 + 末尾 `#[allow]`
/// 兜底）：项目规则 H2 不允许用抑制属性绕检查，而四类平台之外的目标本来就不该
/// 有硬解，给一个真正的 `Err` 函数即可。
#[cfg(target_os = "windows")]
fn hardware_device_type() -> Result<sys::AVHWDeviceType, String> {
    Ok(sys::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA)
}

#[cfg(all(unix, not(target_os = "android"), not(target_os = "macos")))]
fn hardware_device_type() -> Result<sys::AVHWDeviceType, String> {
    Ok(sys::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI)
}

#[cfg(target_os = "android")]
fn hardware_device_type() -> Result<sys::AVHWDeviceType, String> {
    Ok(sys::AVHWDeviceType::AV_HWDEVICE_TYPE_MEDIACODEC)
}

#[cfg(target_os = "macos")]
fn hardware_device_type() -> Result<sys::AVHWDeviceType, String> {
    Ok(sys::AVHWDeviceType::AV_HWDEVICE_TYPE_VIDEOTOOLBOX)
}

/// 四类平台之外（wasm 等）：没有硬解，直接报错走软解。
#[cfg(not(any(
    target_os = "windows",
    target_os = "android",
    target_os = "macos",
    all(unix, not(target_os = "android"), not(target_os = "macos"))
)))]
fn hardware_device_type() -> Result<sys::AVHWDeviceType, String> {
    Err("当前平台没有可用的硬解设备类型".to_string())
}
/// `get_format` 回调：在解码器报告的候选像素格式里挑一个。
///
/// 规则：Android 原样返回 `AV_PIX_FMT_MEDIACODEC`；桌面优先返回本平台硬解格式
/// （`preferred_hw_pix_fmt`：D3D11 / VAAPI / VideoToolbox），帧池由 FFmpeg 依据
/// `hw_device_ctx` 自动建立；候选里没有对应硬解格式时才挑软件格式。
/// 驱动注册了硬解但实际不支持（出不来帧）的情况由播放器的无帧超时降级软解兜底。
unsafe extern "C" fn hw_get_format(
    _ctx: *mut sys::AVCodecContext,
    formats: *const sys::AVPixelFormat,
) -> sys::AVPixelFormat {
    if formats.is_null() {
        return sys::AVPixelFormat::AV_PIX_FMT_NONE;
    }
    // MediaCodec 的候选列表**只有** `AV_PIX_FMT_MEDIACODEC` 一项
    // （libavcodec/mediacodecdec_common.c 的 `pix_fmts[]`），而 `ff_get_format` 会校验
    // 回调返回值必须在这个列表里（「not in possible list」直接返回 NONE）。
    // 所以 Android 必须原样返回它，挑软件格式会让硬解直接失败。
    //
    // 注意：这里返回 MEDIACODEC 只决定**协商结果**，是否走 Surface 由解码器自己看
    // `s->surface`：没有 surface 时 `mcdec_map_color_format` 返回可读的 NV12/NV21 等，
    // 帧直接落在系统内存里，`sws_scale` 能转 RGBA —— 这正是我们要的路径。
    #[cfg(target_os = "android")]
    {
        let mut index = 0;
        loop {
            let format = *formats.add(index);
            if format == sys::AVPixelFormat::AV_PIX_FMT_NONE {
                break;
            }
            if format == sys::AVPixelFormat::AV_PIX_FMT_MEDIACODEC {
                return format;
            }
            index += 1;
        }
        eprintln!("[decoder] get_format 收到的候选里没有 MEDIACODEC");
    }
    // 桌面：优先协商与本平台设备类型对应的硬解格式（Windows D3D11 / Linux VAAPI /
    // macOS VideoToolbox）。挑软件格式会让挂了 hw_device_ctx 的会话实际走 CPU 软解。
    // 帧池由 FFmpeg 依据 hw_device_ctx 自动建立；驱动不支持时由播放器 empty_runs 降级软解。
    if let Some(want) = preferred_hw_pix_fmt() {
        let mut index = 0;
        loop {
            let format = *formats.add(index);
            if format == sys::AVPixelFormat::AV_PIX_FMT_NONE {
                break;
            }
            if format == want {
                return format;
            }
            index += 1;
        }
    }
    // 没有对应的硬解格式：挑软件格式。
    let mut index = 0;
    loop {
        let format = *formats.add(index);
        if format == sys::AVPixelFormat::AV_PIX_FMT_NONE {
            break;
        }
        if !is_hardware_format(format) {
            return format;
        }
        index += 1;
    }
    *formats
}

/// 本平台 get_format 应优先协商的硬解像素格式（Android 在回调里单独处理）。
#[cfg(target_os = "windows")]
fn preferred_hw_pix_fmt() -> Option<sys::AVPixelFormat> {
    Some(sys::AVPixelFormat::AV_PIX_FMT_D3D11)
}

#[cfg(all(unix, not(target_os = "android"), not(target_os = "macos")))]
fn preferred_hw_pix_fmt() -> Option<sys::AVPixelFormat> {
    Some(sys::AVPixelFormat::AV_PIX_FMT_VAAPI)
}

#[cfg(target_os = "macos")]
fn preferred_hw_pix_fmt() -> Option<sys::AVPixelFormat> {
    Some(sys::AVPixelFormat::AV_PIX_FMT_VIDEOTOOLBOX)
}

#[cfg(any(target_os = "android", not(any(target_os = "windows", unix))))]
fn preferred_hw_pix_fmt() -> Option<sys::AVPixelFormat> {
    None
}

/// 判断像素格式是否是显存里的硬解格式（D3D11 / VAAPI / CUDA / MediaCodec 等）。
fn is_hardware_format(format: sys::AVPixelFormat) -> bool {
    matches!(
        format,
        sys::AVPixelFormat::AV_PIX_FMT_D3D11
            | sys::AVPixelFormat::AV_PIX_FMT_D3D11VA_VLD
            | sys::AVPixelFormat::AV_PIX_FMT_VAAPI
            | sys::AVPixelFormat::AV_PIX_FMT_CUDA
            | sys::AVPixelFormat::AV_PIX_FMT_MEDIACODEC
            | sys::AVPixelFormat::AV_PIX_FMT_VIDEOTOOLBOX
            | sys::AVPixelFormat::AV_PIX_FMT_VULKAN
            | sys::AVPixelFormat::AV_PIX_FMT_OPENCL
    )
}
/// 按名字找解码器并打开一个可用于解码的上下文。
///
/// 返回 `None` 表示这个名字在本机构建里不可用（没编进去 / 打开失败），调用方换下一个候选。
fn try_open_named(
    name: &str,
    params: *mut sys::AVCodecParameters,
    hardware: bool,
    surface: *mut std::ffi::c_void,
) -> Result<*mut sys::AVCodecContext, String> {
    let c_name = CString::new(name).map_err(|_| format!("解码器名 {name} 含 NUL"))?;
    unsafe {
        let decoder = sys::avcodec_find_decoder_by_name(c_name.as_ptr());
        if decoder.is_null() {
            return Err(format!("{name}: 本机构建没有该解码器"));
        }
        let context = sys::avcodec_alloc_context3(decoder);
        if context.is_null() {
            return Err(format!("{name}: 分配上下文失败"));
        }
        let copy = sys::avcodec_parameters_to_context(context, params);
        if copy < 0 {
            let mut owned = context;
            sys::avcodec_free_context(&mut owned);
            return Err(format!("{name}: 复制编码参数失败：{}", error_text(copy)));
        }
        // thread_count = 0 让 FFmpeg 按 CPU 核数自动选择帧级多线程。
        (*context).thread_count = 0;
        // 硬解必须先把设备上下文挂上，否则 *_d3d11va / *_vaapi 这类解码器虽然能 open2 成功，
        // 但解不出任何帧（send_packet 直接报错），unit test 实测「打开成功、共解码 0 帧」。
        // 设备建不出来就当这个候选不可用，退回下一个（软解一定可用）。
        let device = if hardware {
            match attach_hw_device(context, surface) {
                Ok(device) => device,
                Err(reason) => {
                    let mut owned = context;
                    sys::avcodec_free_context(&mut owned);
                    return Err(format!("{name}: {reason}"));
                }
            }
        } else {
            ptr::null_mut()
        };
        // D3D11VA / VAAPI / MediaCodec 这类解码器要求 open2 之前就有 hw_frames_ctx，
        // 否则 send_packet 一路 Invalid argument、一帧都出不来（实测）。
        // 这里用设备上下文配一份可写帧池；建不出来就判该候选不可用，交给下一个。
        if hardware && !device.is_null() {
            (*context).get_format = Some(hw_get_format);
        }
        // Android：ndk_codec=1 用 NDK AMediaCodec 建解码器。JVM 由 android_main 通过
        // register_java_vm 注册，FFmpeg 借它查 MediaCodecList 选硬件 codec（c2.qti / OMX.qcom）；
        // 不注册只能按类型创建，真机上拿到的是 c2.android.* 软件解码器。
        let mut options: *mut sys::AVDictionary = ptr::null_mut();
        if hardware && cfg!(target_os = "android") {
            sys::av_dict_set(&mut options, c"ndk_codec".as_ptr(), c"1".as_ptr(), 0);
        }
        let opened = sys::avcodec_open2(context, decoder, &mut options);
        sys::av_dict_free(&mut options);
        if opened < 0 {
            release_hw_device(device);
            let mut owned = context;
            sys::avcodec_free_context(&mut owned);
            return Err(format!("{name}: 打开失败：{}", error_text(opened)));
        }
        // 帧池必须在 open2 之后建：avcodec_get_hw_frames_parameters 要求上下文已打开，
        // 提前调会访问未初始化的 codec 描述符，实测直接 SIGSEGV。
        if hardware && !device.is_null() {
            // MediaCodec 不需要 hw_frames_ctx：它输出的帧可以直接 av_hwframe_transfer_data
            // 下载。强行建帧池反而报「取硬解帧参数失败：No such file or directory」
            // （真机实测），所以这一种跳过。
            // 不再手工建 hw_frames_ctx：只挂 hw_device_ctx 时 FFmpeg 在 get_format 协商出硬解格式后
            // 自己建帧池；手工建还会取错 hw_config（DXVA2 vs D3D11VA）而失败。
            // context 已持有自己的设备引用，这里释放本函数持有的那份。
            release_hw_device(device);
        }
        Ok(context)
    }
}

/// 把进程的 JavaVM 交给 FFmpeg（Android 启动时调一次，早于任何解码器打开）。
///
/// `*_mediacodec` 选 codec 名要走 JNI 的 MediaCodecList（跳过 OMX.google / c2.android
/// 软件实现）；没有 JVM 时日志是 `Failed to getCodecNameByType`，随后退回系统默认
/// 解码器，H.264 在小米平板 5 Pro 上就是纯软件的 c2.android.avc.decoder（真机实测）。
#[cfg(target_os = "android")]
pub fn register_java_vm(vm: *mut std::ffi::c_void) {
    unsafe extern "C" {
        fn av_jni_set_java_vm(vm: *mut std::ffi::c_void, log_ctx: *mut std::ffi::c_void) -> std::os::raw::c_int;
    }
    if vm.is_null() {
        eprintln!("[decoder] JavaVM 指针为空，MediaCodec 只能按类型选解码器");
        return;
    }
    let rc = unsafe { av_jni_set_java_vm(vm, ptr::null_mut()) };
    eprintln!("[decoder] 注册 JavaVM 给 FFmpeg：rc={rc}");
}

/// 打开解码器：硬解优先，全部失败退回软解。
///
/// 返回 `(解码器上下文, 是否硬解)`；上下文由调用方负责 `close_decoder`。
pub fn open_decoder(
    params: *mut sys::AVCodecParameters,
) -> Result<(*mut sys::AVCodecContext, bool), String> {
    open_decoder_with_surface(params, ptr::null_mut())
}

/// 同 `open_decoder`，但可以把 Android 的 ANativeWindow 交给 MediaCodec 直出。
///
/// `surface` 为空时行为与 `open_decoder` 完全一致（桌面 / 软解路径）。
pub fn open_decoder_with_surface(
    params: *mut sys::AVCodecParameters,
    surface: *mut std::ffi::c_void,
) -> Result<(*mut sys::AVCodecContext, bool), String> {
    if params.is_null() {
        return Err("编码参数为空".to_string());
    }
    let codec_id = unsafe { (*params).codec_id };

    // 排障用：TD_FORCE_SW_DECODE=1 强制软解，验证硬解链路是否有问题。
    let force_sw = std::env::var_os("TD_FORCE_SW_DECODE").is_some();
    // 硬解不是靠解码器名，而是给普通解码器挂 hw_device_ctx + get_format 选像素格式。
    // 本机 FFmpeg 构建里没有 h264_d3d11va 这种独立解码器（只有 h264 / h264_qsv / h264_cuvid），
    // 所以候选只有两种：软解名配硬解（hardware=true），和纯软解（hardware=false）。
    let mut candidates: Vec<(String, bool)> = Vec::new();
    if let Some(base) = base_decoder_name(codec_id) {
        // 硬解候选要用**专门的解码器名**（`h264_mediacodec`）：普通 `h264` 没有
        // `HW_DEVICE_CTX` 硬件配置，拿它配 hw_frames_ctx 只会得到
        // 「解码器没有 HW_DEVICE_CTX 硬解配置」（真机实测）。
        if !force_sw {
            match hardware_decoder_suffix() {
                // Android：独立的 `h264_mediacodec` 等解码器名。
                Some(suffix) => candidates.push((format!("{base}_{suffix}"), true)),
                // 桌面 / Linux：硬解是给**普通解码器**挂 `hw_device_ctx`。
                None => candidates.push((base.to_string(), true)),
            }
        } else {
            // 排障开关：TD_FORCE_SW_DECODE=1 强制软解。
        }
        // 软解候选：AV1 必须用 libdav1d —— 内置 "av1" 解码器只做硬解，
        // 驱动不支持时 send_packet 不报错但一帧都出不来（实测）。
        let soft = if codec_id == sys::AVCodecID::AV_CODEC_ID_AV1 {
            "libdav1d".to_string()
        } else {
            base.to_string()
        };
        candidates.push((soft, false));
    }
    let mut failures: Vec<String> = Vec::new();
    for (name, hardware) in candidates {
        if std::env::var_os("TD_TRACE_DECODER").is_some() {
            eprintln!("[decoder] 尝试 {name} (hardware={hardware})");
        }
        match try_open_named(&name, params, hardware, surface) {
            Ok(context) => return Ok((context, hardware)),
            Err(reason) => {
                if std::env::var_os("TD_TRACE_DECODER").is_some() {
                    eprintln!("[decoder]   -> {reason}");
                }
                eprintln!("[decoder] {name} 不可用：{reason}");
                failures.push(reason);
            }
        }
    }

    // 通用兜底：按 codec_id 找默认解码器（覆盖白名单外的编码）。
    unsafe {
        let decoder = sys::avcodec_find_decoder(codec_id);
        if !decoder.is_null() {
            let context = sys::avcodec_alloc_context3(decoder);
            if !context.is_null() {
                let copy = sys::avcodec_parameters_to_context(context, params);
                let opened = if copy < 0 {
                    copy
                } else {
                    (*context).thread_count = 0;
                    sys::avcodec_open2(context, decoder, ptr::null_mut())
                };
                if opened >= 0 {
                    return Ok((context, false));
                }
                let mut owned = context;
                sys::avcodec_free_context(&mut owned);
                failures.push(format!("默认解码器打开失败：{}", error_text(opened)));
            }
        } else {
            failures.push(format!("codec_id {codec_id:?} 没有内置解码器"));
        }
    }

    // 排障用：把每个候选的失败原因打出来，定位硬解为什么没起来。
    if std::env::var_os("TD_TRACE_DECODER").is_some() {
        for reason in &failures {
            eprintln!("[decoder] {reason}");
        }
    }
    Err(format!("找不到可用解码器：{}", failures.join("；")))
}

/// 释放 `open_decoder` 返回的上下文（幂等）。
pub fn close_decoder(context: &mut *mut sys::AVCodecContext) {
    if context.is_null() {
        return;
    }
    unsafe {
        sys::avcodec_free_context(context);
    }
    *context = ptr::null_mut();
}

/// 把一帧转成 RGBA（`out_w × out_h × 4` 字节）。
///
/// `sws` 缓存由调用方跨帧复用；尺寸或像素格式变化时内部重建。
pub fn frame_to_rgba(
    frame: *const sys::AVFrame,
    sws: &mut SwsContext,
    out_w: u32,
    out_h: u32,
) -> Result<Vec<u8>, String> {
    if frame.is_null() {
        return Err("帧指针为空".to_string());
    }
    if out_w == 0 || out_h == 0 {
        return Err(format!("输出尺寸非法：{out_w}×{out_h}"));
    }

    let (src_w, src_h, src_fmt) = unsafe {
        (
            (*frame).width,
            (*frame).height,
            (*frame).format,
        )
    };
    if src_w <= 0 || src_h <= 0 {
        return Err(format!("帧尺寸非法：{src_w}×{src_h}"));
    }
    if src_fmt < 0 {
        return Err("帧像素格式未知".to_string());
    }
    // libavutil 用 AVPixelFormat 枚举，AVFrame.format 是裸 c_int，需要逐值转换。
    let src_pix_fmt = unsafe { std::mem::transmute::<i32, sys::AVPixelFormat>(src_fmt) };

    sws.ensure(src_w, src_h, src_pix_fmt, out_w, out_h)?;

    let stride = (out_w * 4) as c_int;
    let mut buffer = vec![0u8; (stride as usize) * (out_h as usize)];
    let mut dst_data: [*mut u8; 4] = [ptr::null_mut(); 4];
    let mut dst_linesize: [c_int; 4] = [0; 4];
    dst_data[0] = buffer.as_mut_ptr();
    dst_linesize[0] = stride;

    let scaled = unsafe {
        sys::sws_scale(
            sws.handle(),
            (*frame).data.as_ptr() as *const *const u8,
            (*frame).linesize.as_ptr(),
            0,
            src_h,
            dst_data.as_mut_ptr(),
            dst_linesize.as_mut_ptr(),
        )
    };
    if scaled <= 0 {
        return Err(format!("sws_scale 失败（{scaled}）"));
    }
    Ok(buffer)
}

/// `sws_getContext` 的缓存：源尺寸 / 像素格式或目标尺寸变化时才重建。
pub struct SwsContext {
    context: ptr::NonNull<sys::SwsContext>,
    /// 当前缓存对应的 (源宽, 源高, 源格式, 目标宽, 目标高)。
    key: Option<(c_int, c_int, i32, u32, u32)>,
}

impl SwsContext {
    /// 新建（底层上下文在首次 \`frame_to_rgba\` 时按实际尺寸创建）。
    pub fn new() -> Self {
        Self {
            context: ptr::NonNull::dangling(),
            key: None,
        }
    }

    /// 底层 \`SwsContext\` 指针，尚未创建时为空。
    fn handle(&self) -> *mut sys::SwsContext {
        if self.key.is_some() {
            self.context.as_ptr()
        } else {
            ptr::null_mut()
        }
    }

    /// 按 (\`src_w\`, \`src_h\`, \`src_fmt\`) → (\`out_w\`, \`out_h\`) 的 RGBA 建立 / 复用缩放上下文。
    fn ensure(
        &mut self,
        src_w: c_int,
        src_h: c_int,
        src_fmt: sys::AVPixelFormat,
        out_w: u32,
        out_h: u32,
    ) -> Result<(), String> {
        let key = (src_w, src_h, src_fmt as i32, out_w, out_h);
        if self.key == Some(key) && !self.handle().is_null() {
            return Ok(());
        }

        // 尺寸或格式变了：丢掉旧上下文，避免 sws_scale 读越界。
        self.release();

        let created = unsafe {
            sys::sws_getContext(
                src_w,
                src_h,
                src_fmt,
                out_w as c_int,
                out_h as c_int,
                sys::AVPixelFormat::AV_PIX_FMT_RGBA,
                SWS_BILINEAR,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        match ptr::NonNull::new(created) {
            Some(context) => {
                self.context = context;
                self.key = Some(key);
                Ok(())
            }
            None => Err(format!(
                "创建 sws 上下文失败（{src_w}×{src_h} → {out_w}×{out_h}）"
            )),
        }
    }

    /// 释放底层上下文（幂等）。
    fn release(&mut self) {
        let handle = self.handle();
        if handle.is_null() {
            return;
        }
        unsafe { sys::sws_freeContext(handle) };
        self.context = ptr::NonNull::dangling();
        self.key = None;
    }

    /// 当前缓存的 (源宽, 源高, 源格式, 目标宽, 目标高)；未创建时为 \`None\`。
    pub fn cached_size(&self) -> Option<(c_int, c_int, i32, u32, u32)> {
        self.key
    }
}

impl Default for SwsContext {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SwsContext {
    fn drop(&mut self) {
        self.release();
    }
}

/// 判断是否是可播放的媒体扩展名（本地文件快速过滤用；网络 URL 交给容器探测）。
pub fn has_media_extension(path: &std::path::Path) -> bool {
    let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "mp4"
            | "mkv"
            | "webm"
            | "mov"
            | "m4v"
            | "avi"
            | "ts"
            | "mts"
            | "m2ts"
            | "flv"
            | "wmv"
            | "mpg"
            | "mpeg"
            | "ogv"
            | "3gp"
            | "mp3"
            | "m4a"
            | "aac"
            | "flac"
            | "ogg"
            | "opus"
            | "wav"
    )
}
