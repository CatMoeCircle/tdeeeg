//! MP4 视频壁纸：Media Foundation（系统解码器，硬解优先）主路径 + FFmpeg 软解兜底。
//!
//! 两条路径都把帧送进同一个通道（`VideoMsg`），UI 侧只认「最新一帧」：
//! - Media Foundation：`IMFSourceReader` 后台线程解码，按 pts 控速，EOF 重开 reader 循环；
//! - FFmpeg：`src/ui/ffmpeg_video.rs` 进程内解码（Windows 用随 exe 分发的 FFmpeg DLL），
//!   复用查看器的 `FFmpegPlayer`；不启动外部 ffmpeg.exe。
//!
//! MF 打不开（编解码器/容器不支持）时会发 `VideoMsg::Failed`，`backdrop` 收到后换 FFmpeg 重来。

#![cfg(windows)]

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::ColorImage;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFSourceReader, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFMediaType_Video, MFStartup, MFVideoFormat_RGB32, MFSTARTUP_FULL,
    MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

use super::ffmpeg_video;

/// 解码上限：壁纸铺在内容区上，超过这个尺寸肉眼没差别，纹理上传却贵得多。
const MAX_DIM: u32 = 1600;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// Windows Media Foundation（系统解码器；DXVA 可用时是硬件解码）
    MediaFoundation,
    /// FFmpeg（进程内；Windows 为共享 DLL）软解兜底
    Ffmpeg,
}

pub enum VideoMsg {
    Frame(ColorImage),
    /// 这个后端起不来（打不开文件 / 不支持的编码），让调用方换下一个后端
    Failed,
}

pub struct Player {
    pub rx: Receiver<VideoMsg>,
    pub backend: Backend,
    stop: Arc<AtomicBool>,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// 起一个后台解码线程。两种后端都失败时返回 None。
pub fn start(path: &Path, ctx: eframe::egui::Context, backend: Backend) -> Option<Player> {
    if backend == Backend::Ffmpeg && !ffmpeg_video::available() {
        return None;
    }
    let (tx, rx) = mpsc::sync_channel::<VideoMsg>(2);
    let stop = Arc::new(AtomicBool::new(false));
    let thread_path = path.to_path_buf();
    let thread_stop = Arc::clone(&stop);
    let spawn = match backend {
        Backend::MediaFoundation => std::thread::Builder::new()
            .name("mf-wallpaper".to_owned())
            .spawn(move || {
                if let Err(e) = mf_loop(&thread_path, &tx, &thread_stop, &ctx) {
                    eprintln!("[wallpaper] Media Foundation 解码失败 {thread_path:?}: {e}");
                    let _ = tx.send(VideoMsg::Failed);
                }
            }),
        Backend::Ffmpeg => std::thread::Builder::new()
            .name("ffmpeg-wallpaper".to_owned())
            .spawn(move || {
                if let Err(e) = ffmpeg_video::run(&thread_path, &tx, &thread_stop, &ctx) {
                    eprintln!("[wallpaper] FFmpeg 软解失败 {thread_path:?}: {e}");
                    let _ = tx.send(VideoMsg::Failed);
                }
            }),
    };
    spawn.ok()?;
    Some(Player { rx, backend, stop })
}

fn mf_loop(
    path: &Path,
    tx: &SyncSender<VideoMsg>,
    stop: &AtomicBool,
    ctx: &eframe::egui::Context,
) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| format!("MFStartup: {e}"))?;
    }

    let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    let mut reader = unsafe { open_reader(path) }?;
    let (mut width, mut height) = unsafe { output_size(&reader) }?;
    let mut frame_bytes = (width as usize) * (height as usize) * 4;
    let mut pts_base: i64 = 0;
    let mut clock_base = Instant::now();

    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut flags = 0u32;
        let mut pts = 0i64;
        let mut sample = None;
        if unsafe {
            reader.ReadSample(
                stream,
                0,
                None,
                Some(&mut flags),
                Some(&mut pts),
                Some(&mut sample),
            )
        }
        .is_err()
        {
            return Ok(());
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            // 循环播放：重开 reader（比 seek 简单，代价是每个循环读一次文件头）
            match unsafe { open_reader(path) } {
                Ok(next) => {
                    reader = next;
                    if let Ok((w2, h2)) = unsafe { output_size(&reader) } {
                        if w2 > 0 && h2 > 0 {
                            width = w2;
                            height = h2;
                            frame_bytes = (w2 as usize) * (h2 as usize) * 4;
                        }
                    }
                    pts_base = pts;
                    clock_base = Instant::now();
                    continue;
                }
                Err(_) => return Ok(()),
            }
        }
        let Some(sample) = sample else { continue };

        let bytes = unsafe { sample_bytes(&sample) }?;
        if bytes.len() < frame_bytes {
            continue;
        }
        let image = bytes_to_image(&bytes[..frame_bytes], width, height);

        // 按时间戳控速：解码远比播放快，不控速会瞬间跑完整个视频
        let due = clock_base + Duration::from_millis(((pts - pts_base).max(0) / 10_000) as u64);
        sleep_until(due, stop);
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        match tx.try_send(VideoMsg::Frame(image)) {
            Ok(()) => ctx.request_repaint(),
            // 满了说明 UI 跟不上：丢这一帧，不阻塞解码
            Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => return Ok(()),
        }
    }
}

unsafe fn open_reader(path: &Path) -> Result<IMFSourceReader, String> {
    let mut attrs: Option<IMFAttributes> = None;
    unsafe { MFCreateAttributes(&mut attrs, 2) }.map_err(|e| format!("MFCreateAttributes: {e}"))?;
    let attrs = attrs.ok_or("MFCreateAttributes 返回空")?;
    unsafe {
        // 打开「视频处理」才有色彩转换/缩放 MFT，否则 RGB32 输出协商不出来
        attrs
            .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
            .map_err(|e| format!("enable video processing: {e}"))?;
    }

    let url = windows::core::HSTRING::from(path.display().to_string());
    let reader = unsafe { MFCreateSourceReaderFromURL(&url, &attrs) }
        .map_err(|e| format!("MFCreateSourceReaderFromURL: {e}"))?;

    let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    unsafe {
        reader
            .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
            .map_err(|e| format!("deselect streams: {e}"))?;
        reader
            .SetStreamSelection(stream, true)
            .map_err(|e| format!("select video stream: {e}"))?;
    }

    let native = unsafe { reader.GetNativeMediaType(stream, 0) }
        .map_err(|e| format!("GetNativeMediaType: {e}"))?;
    let raw = unsafe { native.GetUINT64(&MF_MT_FRAME_SIZE) }.unwrap_or(0);
    let (mut w, mut h) = ((raw >> 32) as u32, raw as u32);
    if w == 0 || h == 0 {
        return Err("视频没有帧尺寸".to_owned());
    }
    let scale = (MAX_DIM as f32 / w.max(h) as f32).min(1.0);
    w = (((w as f32 * scale) as u32) / 2 * 2).max(2);
    h = (((h as f32 * scale) as u32) / 2 * 2).max(2);

    let out = unsafe { MFCreateMediaType() }.map_err(|e| format!("MFCreateMediaType: {e}"))?;
    unsafe {
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| format!("major type: {e}"))?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .map_err(|e| format!("subtype: {e}"))?;
        out.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)
            .map_err(|e| format!("frame size: {e}"))?;
    }
    unsafe { reader.SetCurrentMediaType(stream, None, &out) }
        .map_err(|e| format!("SetCurrentMediaType(RGB32): {e}"))?;
    Ok(reader)
}

unsafe fn output_size(reader: &IMFSourceReader) -> Result<(u32, u32), String> {
    let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    let t = unsafe { reader.GetCurrentMediaType(stream) }
        .map_err(|e| format!("GetCurrentMediaType: {e}"))?;
    let raw = unsafe { t.GetUINT64(&MF_MT_FRAME_SIZE) }.map_err(|e| format!("frame size: {e}"))?;
    Ok(((raw >> 32) as u32, raw as u32))
}

unsafe fn sample_bytes(
    sample: &windows::Win32::Media::MediaFoundation::IMFSample,
) -> Result<Vec<u8>, String> {
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }
        .map_err(|e| format!("ConvertToContiguousBuffer: {e}"))?;
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut len: u32 = 0;
    unsafe { buffer.Lock(&mut ptr, None, Some(&mut len)) }.map_err(|e| format!("Lock: {e}"))?;
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec();
    let _ = unsafe { buffer.Unlock() };
    Ok(bytes)
}

/// MF 源读取器输出的 RGB32 是 BGRA、自上而下（实际：绿色顶条翻到下面去了，
/// 说明没有 DIB 那种自下而上），这里只做 BGRA→RGBA，不做翻转。
fn bytes_to_image(bytes: &[u8], width: u32, height: u32) -> ColorImage {
    let (w, h) = (width as usize, height as usize);
    let mut pixels = Vec::with_capacity(w * h);
    for y in 0..h {
        let row = y * w * 4;
        for x in 0..w {
            let i = row + x * 4;
            pixels.push(eframe::egui::Color32::from_rgba_unmultiplied(
                bytes[i + 2],
                bytes[i + 1],
                bytes[i],
                255,
            ));
        }
    }
    ColorImage::new([w, h], pixels)
}

fn sleep_until(due: Instant, stop: &AtomicBool) {
    loop {
        let now = Instant::now();
        if now >= due || stop.load(Ordering::Relaxed) {
            return;
        }
        std::thread::sleep((due - now).min(Duration::from_millis(10)));
    }
}
