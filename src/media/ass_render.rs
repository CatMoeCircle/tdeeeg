//! ASS 叠加层渲染后端。
//!
//! Windows 走 FFmpeg 的 `avfilter` 链里的 libass（`ass` 滤镜，alpha=1）：
//! 字体回退、样式继承、边距定位、描边 / 阴影 / 模糊、淡入淡出与各类 `\\t` 动画
//! 全部由 libass 负责，和桌面专业播放器同一套排版语义。
//! FFmpeg 在 Windows 上是本仓库精简构建的共享 DLL，libass 已编进 `avfilter` DLL，但不导出
//! `ass_*` 符号，所以只能通过 avfilter 调用，不能直接链接 libass。
//!
//! 安卓直接链接独立的 libass.so（libass-android 0.5.1 预构建，见
//! `packaging/android/fetch-libass.sh`），调用 libass C API 渲染 `ASS_Image` 位图列表，
//! 与 Windows 的 avfilter 路径使用同一套 libass 排版 / 动画语义。
//!
//! Linux / macOS 与 Windows 使用同一套技术栈：FFmpeg `avfilter` 的 libass `ass` 滤镜
//! （静态 libavfilter + 系统 libass；理论接入，尚未在真机 / 目标平台验证）。

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod libass {
    use std::ffi::{c_char, c_int, c_uint, c_void, CString};
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::sync::Once;

    use eframe::egui::ColorImage;
    use ffmpeg_sys_next as sys;

    use super::super::ffmpeg_decoder::error_text;

    #[repr(C)]
    struct AVFilterGraph {
        _opaque: [u8; 0],
    }

    #[repr(C)]
    struct AVFilterContext {
        _opaque: [u8; 0],
    }

    #[repr(C)]
    struct AVFilter {
        _opaque: [u8; 0],
    }

    extern "C" {
        fn avfilter_graph_alloc() -> *mut AVFilterGraph;
        fn avfilter_graph_free(graph: *mut *mut AVFilterGraph);
        fn avfilter_get_by_name(name: *const c_char) -> *const AVFilter;
        fn avfilter_graph_create_filter(
            filt_ctx: *mut *mut AVFilterContext,
            filt: *const AVFilter,
            name: *const c_char,
            args: *const c_char,
            opaque: *mut c_void,
            graph_ctx: *mut AVFilterGraph,
        ) -> c_int;
        fn avfilter_link(
            src: *mut AVFilterContext,
            srcpad: c_uint,
            dst: *mut AVFilterContext,
            dstpad: c_uint,
        ) -> c_int;
        fn avfilter_graph_config(graph: *mut AVFilterGraph, log_ctx: *mut c_void) -> c_int;
        fn av_buffersrc_add_frame_flags(
            ctx: *mut AVFilterContext,
            frame: *mut sys::AVFrame,
            flags: c_int,
        ) -> c_int;
        fn av_buffersink_get_frame(ctx: *mut AVFilterContext, frame: *mut sys::AVFrame) -> c_int;
    }

    const AV_BUFFERSRC_FLAG_KEEP_REF: c_int = 1 << 3;

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);
    static SILENCE_INFO_LOG: Once = Once::new();

    struct GraphGuard(*mut AVFilterGraph);

    impl GraphGuard {
        fn new() -> Result<Self, String> {
            let graph = unsafe { avfilter_graph_alloc() };
            if graph.is_null() {
                return Err("avfilter_graph_alloc 失败".into());
            }
            Ok(Self(graph))
        }
    }

    impl Drop for GraphGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { avfilter_graph_free(&mut self.0) };
            }
        }
    }

    struct FrameGuard(*mut sys::AVFrame);

    impl FrameGuard {
        fn new() -> Result<Self, String> {
            let frame = unsafe { sys::av_frame_alloc() };
            if frame.is_null() {
                return Err("av_frame_alloc 失败".into());
            }
            Ok(Self(frame))
        }
    }

    impl Drop for FrameGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { sys::av_frame_free(&mut self.0) };
            }
        }
    }

    fn c_string(value: &str) -> Result<CString, String> {
        CString::new(value).map_err(|_| "ASS 滤镜参数包含 NUL 字符".to_string())
    }

    /// 转义 avfilter 选项值里的分隔符；Windows 盘符的 `:` 也必须转义，
    /// 否则 `filename=C:/...` 会被拆成 `filename=C` 与下一个选项。
    fn escape_filter_value(value: &str) -> String {
        let mut escaped = String::with_capacity(value.len() + 8);
        for ch in value.chars() {
            if matches!(ch, '\\' | ':' | '\'' | ',' | ';' | '[' | ']') {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
        escaped
    }

    fn filter_path(path: &Path) -> String {
        escape_filter_value(&path.to_string_lossy().replace('\\', "/"))
    }

    fn font_extension(data: &[u8]) -> &'static str {
        if data.starts_with(b"OTTO") {
            "otf"
        } else if data.starts_with(b"ttcf") {
            "ttc"
        } else {
            "ttf"
        }
    }

    /// 每次渲染建一条最小滤镜链 `buffer -> ass -> buffersink`，只跑一张透明 RGBA 帧。
    /// libass 的 `alpha=1` 输出预乘 RGBA，可直接交给 egui 的预乘纹理。
    fn render_filter_frame(
        fonts_dir: &Path,
        script_path: &Path,
        width: u32,
        height: u32,
        at_ms: i64,
    ) -> Result<Arc<ColorImage>, String> {
        let graph = GraphGuard::new()?;
        let graph_ptr = graph.0;

        let buffer_filter = unsafe { avfilter_get_by_name(b"buffer\0".as_ptr().cast()) };
        let ass_filter = unsafe { avfilter_get_by_name(b"ass\0".as_ptr().cast()) };
        let sink_filter = unsafe { avfilter_get_by_name(b"buffersink\0".as_ptr().cast()) };
        if buffer_filter.is_null() || sink_filter.is_null() {
            return Err("当前 FFmpeg 缺少 buffer / buffersink 滤镜".into());
        }
        if ass_filter.is_null() {
            return Err("当前 FFmpeg 的 avfilter 未包含 libass（ass 滤镜）".into());
        }

        let buffer_args = c_string(&format!(
            "video_size={width}x{height}:pix_fmt=rgba:time_base=1/1000:frame_rate=25/1"
        ))?;
        let ass_args = c_string(&format!(
            "filename={}:fontsdir={}:alpha=1:original_size={width}x{height}",
            filter_path(script_path),
            filter_path(fonts_dir),
        ))?;
        let buffer_name = c_string("in")?;
        let ass_name = c_string("ass")?;
        let sink_name = c_string("out")?;

        let mut buffer_ctx: *mut AVFilterContext = ptr::null_mut();
        let rc = unsafe {
            avfilter_graph_create_filter(
                &mut buffer_ctx,
                buffer_filter,
                buffer_name.as_ptr(),
                buffer_args.as_ptr(),
                ptr::null_mut(),
                graph_ptr,
            )
        };
        if rc < 0 {
            return Err(format!("创建 buffer 视频源失败：{}", error_text(rc)));
        }

        let mut ass_ctx: *mut AVFilterContext = ptr::null_mut();
        let rc = unsafe {
            avfilter_graph_create_filter(
                &mut ass_ctx,
                ass_filter,
                ass_name.as_ptr(),
                ass_args.as_ptr(),
                ptr::null_mut(),
                graph_ptr,
            )
        };
        if rc < 0 {
            return Err(format!("创建 libass 字幕滤镜失败：{}", error_text(rc)));
        }

        let mut sink_ctx: *mut AVFilterContext = ptr::null_mut();
        let rc = unsafe {
            avfilter_graph_create_filter(
                &mut sink_ctx,
                sink_filter,
                sink_name.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                graph_ptr,
            )
        };
        if rc < 0 {
            return Err(format!("创建 buffersink 失败：{}", error_text(rc)));
        }

        let rc = unsafe { avfilter_link(buffer_ctx, 0, ass_ctx, 0) };
        if rc < 0 {
            return Err(format!("连接视频源到 ass 滤镜失败：{}", error_text(rc)));
        }
        let rc = unsafe { avfilter_link(ass_ctx, 0, sink_ctx, 0) };
        if rc < 0 {
            return Err(format!(
                "连接 ass 滤镜到 buffersink 失败：{}",
                error_text(rc)
            ));
        }
        let rc = unsafe { avfilter_graph_config(graph_ptr, ptr::null_mut()) };
        if rc < 0 {
            return Err(format!("配置 ASS 滤镜链失败：{}", error_text(rc)));
        }

        let input = FrameGuard::new()?;
        let output = FrameGuard::new()?;
        unsafe {
            (*input.0).format = sys::AVPixelFormat::AV_PIX_FMT_RGBA as c_int;
            (*input.0).width = width as c_int;
            (*input.0).height = height as c_int;
            (*input.0).pts = at_ms.max(0);
        }
        let rc = unsafe { sys::av_frame_get_buffer(input.0, 32) };
        if rc < 0 {
            return Err(format!("分配透明字幕底帧失败：{}", error_text(rc)));
        }
        unsafe {
            for plane in 0..(*input.0).data.len() {
                let data = (*input.0).data[plane];
                if data.is_null() {
                    continue;
                }
                let linesize = (*input.0).linesize[plane];
                if linesize > 0 {
                    ptr::write_bytes(data, 0, linesize as usize * height as usize);
                }
            }
        }

        let rc = unsafe {
            av_buffersrc_add_frame_flags(buffer_ctx, input.0, AV_BUFFERSRC_FLAG_KEEP_REF)
        };
        if rc < 0 {
            return Err(format!("送入字幕帧失败：{}", error_text(rc)));
        }

        let mut rc = unsafe { av_buffersink_get_frame(sink_ctx, output.0) };
        if rc < 0 {
            // 某些滤镜会等 EOS 才吐出缓冲帧；补一次空帧再取。
            let eof = unsafe { av_buffersrc_add_frame_flags(buffer_ctx, ptr::null_mut(), 0) };
            if eof < 0 {
                return Err(format!("结束字幕滤镜输入失败：{}", error_text(eof)));
            }
            rc = unsafe { av_buffersink_get_frame(sink_ctx, output.0) };
        }
        if rc < 0 {
            return Err(format!("读取 libass 渲染结果失败：{}", error_text(rc)));
        }

        let frame = unsafe { &*output.0 };
        let out_width = frame.width.max(0) as usize;
        let out_height = frame.height.max(0) as usize;
        if out_width == 0
            || out_height == 0
            || out_width != width as usize
            || out_height != height as usize
        {
            return Err(format!(
                "libass 输出尺寸异常：{out_width}x{out_height}，期望 {width}x{height}"
            ));
        }
        if frame.format != sys::AVPixelFormat::AV_PIX_FMT_RGBA as c_int {
            return Err(format!("libass 输出像素格式不是 RGBA：{}", frame.format));
        }
        if frame.data[0].is_null() {
            return Err("libass 输出帧为空".into());
        }
        let stride = frame.linesize[0];
        let row_bytes = out_width * 4;
        if stride < row_bytes as c_int {
            return Err(format!("libass 输出行跨度异常：{stride} < {row_bytes}"));
        }
        let stride = stride as usize;
        let raw =
            unsafe { std::slice::from_raw_parts(frame.data[0], stride.saturating_mul(out_height)) };
        let mut pixels = Vec::with_capacity(row_bytes * out_height);
        for row in 0..out_height {
            let start = row * stride;
            let Some(line) = raw.get(start..start + row_bytes) else {
                return Err("libass 输出帧越界".into());
            };
            pixels.extend_from_slice(line);
        }
        Ok(Arc::new(ColorImage::from_rgba_premultiplied(
            [out_width, out_height],
            &pixels,
        )))
    }

    pub(in super::super) struct LibassRenderer {
        width: u32,
        height: u32,
        /// 临时目录：放当前会话的字体附件和每帧拼好的脚本。
        dir: PathBuf,
        script_path: PathBuf,
    }

    impl LibassRenderer {
        pub(in super::super) fn new(
            width: u32,
            height: u32,
            _play_res: (u32, u32),
            fonts: &[Vec<u8>],
        ) -> Result<Self, String> {
            if width == 0 || height == 0 {
                return Err(format!("ASS 输出尺寸无效：{width}x{height}"));
            }
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("tdeeeg-ass-{}-{id}", std::process::id()));
            let fonts_dir = dir.join("fonts");
            std::fs::create_dir_all(&fonts_dir)
                .map_err(|error| format!("创建 ASS 临时目录失败：{error}"))?;
            // 每次重建滤镜图 libass 都会在 INFO 级别打印 API / 字体选择日志；播放线程
            // 按事件重建图时会把 stderr 刷满，这里只保留错误级别日志。
            SILENCE_INFO_LOG.call_once(|| unsafe {
                sys::av_log_set_level(sys::AV_LOG_ERROR);
            });
            for (index, font) in fonts.iter().enumerate() {
                if font.is_empty() {
                    continue;
                }
                let path = fonts_dir.join(format!("font-{index}.{}", font_extension(font)));
                std::fs::write(&path, font)
                    .map_err(|error| format!("写入 ASS 字体附件失败：{error}"))?;
            }
            let script_path = dir.join("subtitle.ass");
            Ok(Self {
                width,
                height,
                dir,
                script_path,
            })
        }

        pub(in super::super) fn render_script(
            &mut self,
            script_text: &str,
            at_ms: i64,
        ) -> Result<Arc<ColorImage>, String> {
            std::fs::write(&self.script_path, script_text)
                .map_err(|error| format!("写入 ASS 临时脚本失败：{error}"))?;
            render_filter_frame(
                &self.dir.join("fonts"),
                &self.script_path,
                self.width,
                self.height,
                at_ms,
            )
        }
    }

    impl Drop for LibassRenderer {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn escapes_windows_drive_colons_for_filter_options() {
            let escaped = filter_path(Path::new(r"C:\Temp\tdeeeg 'a,b'\subtitle.ass"));
            assert!(!escaped.contains("C:"));
            assert!(escaped.contains(r"C\:/Temp/tdeeeg"));
            assert!(escaped.contains(r"\'a\,b\'"));
        }

        #[test]
        fn libass_filter_renders_colored_positioned_overlay() {
            let script = [
                "[Script Info]",
                "ScriptType: v4.00+",
                "PlayResX: 640",
                "PlayResY: 360",
                "ScaledBorderAndShadow: yes",
                "",
                "[V4+ Styles]",
                "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding",
                "Style: Default,Arial,40,&H0000FFFF,&H000000FF,&H00FF0000,&H80000000,0,0,0,0,100,100,0,0,1,3,2,2,20,20,20,1",
                "",
                "[Events]",
                "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text",
                r"Dialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,{\an2\pos(480,320)\fs46}TEST",
                "",
            ]
            .join("\n");
            let mut renderer = LibassRenderer::new(640, 360, (640, 360), &[]).expect("renderer");
            let image = renderer.render_script(&script, 1_500).expect("render");
            let [width, height] = image.resolution();
            assert_eq!((width, height), (640, 360));
            let pixels = image.as_raw();
            let mut min_x = width;
            let mut max_x = 0;
            let mut max_alpha = 0u8;
            for y in 0..height {
                for x in 0..width {
                    let alpha = pixels[(y * width + x) * 4 + 3];
                    if alpha > 8 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        max_alpha = max_alpha.max(alpha);
                    }
                }
            }
            assert!(max_alpha > 200, "ASS 叠加层应输出不透明字形：{max_alpha}");
            assert!(
                min_x > width / 2,
                "\\pos(480,320) 应把文字放在画面右半：{min_x}..{max_x}"
            );
        }
    }
}

#[cfg(target_os = "android")]
mod android_libass {
    //! 安卓直接调用 libass C API（独立 libass.so）。
    //!
    //! libass 负责脚本解析、字体选择、样式继承、边距、描边 / 阴影 / 模糊与动画；
    //! 这里只做三件事：准备库 / 字体 / 渲染器，逐帧解析脚本并 `ass_render_frame`，
    //! 再把 libass 返回的 `ASS_Image` 位图列表按顺序合成到透明预乘 RGBA 整帧。

    use std::ffi::{c_char, c_int, c_longlong, c_uchar, c_uint, c_void, CString};
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::Arc;

    use eframe::egui::ColorImage;

    #[repr(C)]
    struct AssLibrary {
        _opaque: [u8; 0],
    }

    #[repr(C)]
    struct AssRendererHandle {
        _opaque: [u8; 0],
    }

    #[repr(C)]
    struct AssTrack {
        _opaque: [u8; 0],
    }

    /// `ass_image`（libass 0.17.3 的公开 ABI；后续版本只会在末尾追加字段）。
    #[repr(C)]
    struct AssImage {
        w: c_int,
        h: c_int,
        stride: c_int,
        bitmap: *mut c_uchar,
        /// RRGGBBTT：最高字节 R，最低字节是透明度（255 = 全透明）。
        color: c_uint,
        dst_x: c_int,
        dst_y: c_int,
        next: *mut AssImage,
        // C 的 enum（IMAGE_TYPE_*）在 AArch64 上是 32 位 int；保留原样对齐 ABI。
        _image_type: c_int,
    }

    #[link(name = "ass")]
    extern "C" {
        fn ass_library_init() -> *mut AssLibrary;
        fn ass_library_done(priv_: *mut AssLibrary);
        fn ass_library_version() -> c_int;
        fn ass_set_extract_fonts(priv_: *mut AssLibrary, extract: c_int);
        fn ass_add_font(
            library: *mut AssLibrary,
            name: *const c_char,
            data: *const c_char,
            data_size: c_int,
        );
        fn ass_renderer_init(priv_: *mut AssLibrary) -> *mut AssRendererHandle;
        fn ass_renderer_done(priv_: *mut AssRendererHandle);
        fn ass_set_frame_size(priv_: *mut AssRendererHandle, w: c_int, h: c_int);
        fn ass_set_storage_size(priv_: *mut AssRendererHandle, w: c_int, h: c_int);
        fn ass_set_fonts(
            priv_: *mut AssRendererHandle,
            default_font: *const c_char,
            default_family: *const c_char,
            dfp: c_int,
            config: *const c_char,
            update: c_int,
        );
        fn ass_set_message_cb(
            priv_: *mut AssLibrary,
            msg_cb: Option<
                unsafe extern "C" fn(
                    level: c_int,
                    fmt: *const c_char,
                    args: *mut c_void,
                    data: *mut c_void,
                ),
            >,
            data: *mut c_void,
        );
        fn ass_read_memory(
            library: *mut AssLibrary,
            buf: *mut c_char,
            bufsize: usize,
            codepage: *const c_char,
        ) -> *mut AssTrack;
        fn ass_free_track(track: *mut AssTrack);
        fn ass_render_frame(
            priv_: *mut AssRendererHandle,
            track: *mut AssTrack,
            now: c_longlong,
            detect_change: *mut c_int,
        ) -> *mut AssImage;
        // libass.so 自带并导出了 Fontconfig 符号。libass 会为自己的 provider 建
        // 独立 FcConfig，但 Fontconfig 写 cache 时会读进程全局 current config；
        // 不把全局 current 也指向应用配置，它就会一直找编译期默认路径并报
        // “No writable cache directories”。这里直接用内嵌 Fontconfig 的 API
        // 安装同一份配置，不额外链接或打包第二个 Fontconfig。
        fn FcConfigCreate() -> *mut c_void;
        fn FcConfigParseAndLoad(config: *mut c_void, file: *const c_char, complain: c_int)
            -> c_int;
        fn FcConfigBuildFonts(config: *mut c_void) -> c_int;
        fn FcConfigSetCurrent(config: *mut c_void) -> c_int;
        fn FcConfigDestroy(config: *mut c_void);
    }

    /// 拥有 libass 库句柄；必须在所有 renderer / track 之后释放，这里由字段顺序保证。
    struct LibraryHandle(*mut AssLibrary);

    impl Drop for LibraryHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { ass_library_done(self.0) };
            }
        }
    }

    struct RendererHandle(*mut AssRendererHandle);

    impl Drop for RendererHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { ass_renderer_done(self.0) };
            }
        }
    }

    struct TrackHandle(*mut AssTrack);

    impl Drop for TrackHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { ass_free_track(self.0) };
            }
        }
    }

    /// 与 Windows 的 avfilter 路径保持同名的字体附件扩展名推断（Windows 也用
    /// font_extension 给写出的临时文件命名）。
    fn font_extension(data: &[u8]) -> &'static str {
        if data.starts_with(b"OTTO") {
            "otf"
        } else if data.starts_with(b"ttcf") {
            "ttc"
        } else {
            "ttf"
        }
    }

    /// libass 的 INFO 级日志（每次解析脚本 / 选字体都会打）在播放线程里会持续刷屏；
    /// Windows 的 avfilter 路径把日志压到 ERROR，这里同样静默。真正的失败由各 API
    /// 返回空指针 / 错误在调用侧处理并打印。`va_list` 按 Android ABI 以指针传递，
    /// 回调不读取它，所以用 `*mut c_void` 占位即可。
    unsafe extern "C" fn ignore_ass_message(
        _level: c_int,
        _fmt: *const c_char,
        _args: *mut c_void,
        _data: *mut c_void,
    ) {
    }

    /// 在应用私有目录生成 Fontconfig 配置：预构建 libass.so 的编译期默认配置里的缓存
    /// 目录是构建机路径、且不会自动写 Android 应用目录，直接 `update=1` 会反复报
    /// 「Cannot load default config file / No writable cache directories」。这里显式列出
    /// 系统字体目录 + 可写 cache，再交给 `ass_set_fonts(..., config, 1)`。
    fn prepare_fontconfig() -> Option<PathBuf> {
        let base = crate::paths::default_data_dir()
            .join("cache")
            .join("fontconfig");
        let cache = base.join("cache");
        if let Err(error) = std::fs::create_dir_all(&cache) {
            eprintln!("[ffmpeg] 创建 ASS 字体缓存目录失败：{error}");
            return None;
        }
        let mut xml = String::from(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n<fontconfig>\n",
        );
        let mut dirs = 0usize;
        for dir in [
            "/system/fonts",
            "/product/fonts",
            "/system_ext/fonts",
            "/odm/fonts",
            "/vendor/fonts",
        ] {
            if Path::new(dir).is_dir() {
                xml.push_str(&format!("  <dir>{dir}</dir>\n"));
                dirs += 1;
            }
        }
        if dirs == 0 {
            return None;
        }
        xml.push_str(&format!(
            "  <cachedir>{}</cachedir>\n</fontconfig>\n",
            cache.display()
        ));
        let config = base.join("fonts.conf");
        if let Err(error) = std::fs::write(&config, xml) {
            eprintln!("[ffmpeg] 写入 ASS Fontconfig 配置失败：{error}");
            return None;
        }
        Some(config)
    }

    /// 让进程全局 Fontconfig current config 也使用我们生成的文件（见 extern 注释）。
    fn install_fontconfig_current(config_path: &Path) {
        use std::sync::Once;
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| {
            let Ok(config_c) = CString::new(config_path.to_string_lossy().as_bytes()) else {
                return;
            };
            unsafe {
                let fc = FcConfigCreate();
                if fc.is_null() {
                    return;
                }
                if FcConfigParseAndLoad(fc, config_c.as_ptr(), 1) == 0
                    || FcConfigBuildFonts(fc) == 0
                {
                    FcConfigDestroy(fc);
                    return;
                }
                if FcConfigSetCurrent(fc) == 0 {
                    FcConfigDestroy(fc);
                } else {
                    // SetCurrent 增加了引用计数；释放我们自己的这份引用。
                    FcConfigDestroy(fc);
                }
            }
        });
    }

    pub(in super::super) struct AndroidLibassRenderer {
        /// 先声明 renderer，Drop 时先于 library 释放（Rust 按字段声明顺序析构）。
        renderer: RendererHandle,
        library: LibraryHandle,
        width: usize,
        height: usize,
    }

    impl AndroidLibassRenderer {
        pub(in super::super) fn new(
            width: u32,
            height: u32,
            _play_res: (u32, u32),
            fonts: &[Vec<u8>],
        ) -> Result<Self, String> {
            if width == 0 || height == 0 {
                return Err(format!("ASS 输出尺寸无效：{width}x{height}"));
            }
            let width_i32 = c_int::try_from(width).map_err(|_| "ASS 输出宽度过大".to_string())?;
            let height_i32 = c_int::try_from(height).map_err(|_| "ASS 输出高度过大".to_string())?;
            let library_ptr = unsafe { ass_library_init() };
            if library_ptr.is_null() {
                return Err("libass 初始化失败（ass_library_init 返回空）".into());
            }
            let library = LibraryHandle(library_ptr);
            let version = unsafe { ass_library_version() };
            if version <= 0 {
                return Err("libass 版本查询失败".into());
            }
            // 与 FFmpeg avfilter 的 ass 滤镜同序：提取开关 → 添加 MKV 字体附件 → 创建
            // renderer → 设置画面尺寸 → 配置字体后端。预构建的 libass.so 内置 Fontconfig，
            // 系统字体通过下面生成的私有配置扫描；MKV 内嵌字体直接 ass_add_font 注册。
            unsafe {
                ass_set_extract_fonts(library.0, 1);
                ass_set_message_cb(library.0, Some(ignore_ass_message), ptr::null_mut());
            }
            for (index, font) in fonts.iter().enumerate() {
                if font.is_empty() {
                    continue;
                }
                let name = CString::new(format!("font-{index}.{}", font_extension(font)))
                    .map_err(|_| "ASS 字体附件名称包含 NUL".to_string())?;
                let data_size = c_int::try_from(font.len())
                    .map_err(|_| format!("ASS 字体附件过大：{} 字节", font.len()))?;
                unsafe {
                    ass_add_font(
                        library.0,
                        name.as_ptr(),
                        font.as_ptr().cast::<c_char>(),
                        data_size,
                    );
                }
            }
            let renderer_ptr = unsafe { ass_renderer_init(library.0) };
            if renderer_ptr.is_null() {
                return Err("libass 渲染器初始化失败（ass_renderer_init 返回空）".into());
            }
            let renderer = RendererHandle(renderer_ptr);
            let fontconfig = prepare_fontconfig();
            if let Some(path) = fontconfig.as_ref() {
                install_fontconfig_current(path);
            }
            let config = fontconfig
                .as_ref()
                .and_then(|path| CString::new(path.to_string_lossy().as_bytes()).ok());
            let config_ptr = config.as_ref().map_or(ptr::null(), |value| value.as_ptr());
            unsafe {
                ass_set_frame_size(renderer.0, width_i32, height_i32);
                ass_set_storage_size(renderer.0, width_i32, height_i32);
                // 与 FFmpeg vf_ass 的 init_ass 一致：自动选择可用字体 provider（本库为
                // Fontconfig），update=1 建缓存；传入应用私有可写配置，避免编译期缓存
                // 路径不可写时的刷屏与重复全量扫描。
                ass_set_fonts(renderer.0, ptr::null(), ptr::null(), 1, config_ptr, 1);
            }
            Ok(Self {
                renderer,
                library,
                width: width as usize,
                height: height as usize,
            })
        }

        pub(in super::super) fn render_script(
            &mut self,
            script_text: &str,
            at_ms: i64,
        ) -> Result<Arc<ColorImage>, String> {
            // ass_read_memory 的签名是 char*（老式 C API）；传一份可写副本，避免把
            // 只读 &str 的指针交给 C。
            let mut script = script_text.as_bytes().to_vec();
            if script.is_empty() || !script_text.contains("[Events]") {
                return Err("ASS 脚本为空或缺少 [Events] 段".into());
            }
            let track_ptr = unsafe {
                ass_read_memory(
                    self.library.0,
                    script.as_mut_ptr().cast::<c_char>(),
                    script.len(),
                    ptr::null(),
                )
            };
            if track_ptr.is_null() {
                return Err("libass 解析 ASS 脚本失败（ass_read_memory 返回空）".into());
            }
            let track = TrackHandle(track_ptr);
            let mut detect_change: c_int = 0;
            let image_head = unsafe {
                ass_render_frame(
                    self.renderer.0,
                    track.0,
                    at_ms.max(0) as c_longlong,
                    &mut detect_change,
                )
            };

            let pixel_count = self.width * self.height;
            let byte_count = pixel_count
                .checked_mul(4)
                .ok_or_else(|| "ASS 输出尺寸溢出".to_string())?;
            let mut pixels = vec![0u8; byte_count];

            let mut cursor = image_head;
            let mut layer_count = 0usize;
            while !cursor.is_null() {
                layer_count += 1;
                if layer_count > 100_000 {
                    return Err("libass 字幕图层链表异常".into());
                }
                // Safety: libass 保证链表节点在下次 render 前有效；这里只读。
                let image = unsafe { &*cursor };
                blend_ass_image(
                    &mut pixels,
                    self.width,
                    self.height,
                    image.w,
                    image.h,
                    image.stride,
                    image.bitmap,
                    image.color,
                    image.dst_x,
                    image.dst_y,
                );
                cursor = image.next;
            }
            Ok(Arc::new(ColorImage::from_rgba_premultiplied(
                [self.width, self.height],
                &pixels,
            )))
        }
    }

    /// 把一个 `ASS_Image` 位图按 libass 的顺序叠到预乘 RGBA 画布上。
    ///
    /// `color` 是 libass 的 RRGGBBTT（TT 为透明度），bitmap 是 8 位 coverage；
    /// 公式与 FFmpeg `vf_subtitles.c::overlay_ass_image` 相同：先算每像素 alpha，
    /// 再用标准 source-over 叠到已有图层上（描边 / 阴影 / 字符按链表顺序）。
    fn blend_ass_image(
        pixels: &mut [u8],
        canvas_width: usize,
        canvas_height: usize,
        w: c_int,
        h: c_int,
        stride: c_int,
        bitmap: *const c_uchar,
        color: c_uint,
        dst_x: c_int,
        dst_y: c_int,
    ) {
        if w <= 0
            || h <= 0
            || stride < w
            || bitmap.is_null()
            || pixels.len() < canvas_width * canvas_height * 4
        {
            return;
        }
        let stride = stride as usize;
        let x0 = i64::from(dst_x).max(0);
        let y0 = i64::from(dst_y).max(0);
        let x1 = (i64::from(dst_x) + i64::from(w)).min(canvas_width as i64);
        let y1 = (i64::from(dst_y) + i64::from(h)).min(canvas_height as i64);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        // RRGGBBTT：最低字节是透明度，不是 alpha。
        let r = ((color >> 24) & 0xFF) as u32;
        let g = ((color >> 16) & 0xFF) as u32;
        let b = ((color >> 8) & 0xFF) as u32;
        let color_alpha = 255 - (color & 0xFF);
        for y in y0..y1 {
            let bitmap_row = y as i64 - i64::from(dst_y);
            if bitmap_row < 0 || bitmap_row >= i64::from(h) {
                continue;
            }
            let row_offset = (bitmap_row as usize) * stride;
            for x in x0..x1 {
                let bitmap_col = x as i64 - i64::from(dst_x);
                if bitmap_col < 0 || bitmap_col >= i64::from(w) {
                    continue;
                }
                // Safety: 已校验 bitmap 非空、行在 [0,h) 内、列在 [0,w) 内；
                // stride >= w 且最后一行仅前 w 个字节有效，所以整行读取都不越界。
                let mask = unsafe { *bitmap.add(row_offset + bitmap_col as usize) };
                if mask == 0 {
                    continue;
                }
                let sa = (color_alpha * u32::from(mask) + 127) / 255;
                if sa == 0 {
                    continue;
                }
                let inv = 255 - sa;
                let offset = (y as usize * canvas_width + x as usize) * 4;
                for (channel, source) in [r, g, b].into_iter().enumerate() {
                    let source = (source * sa + 127) / 255;
                    let dest = u32::from(pixels[offset + channel]);
                    pixels[offset + channel] = (source + (dest * inv + 127) / 255).min(255) as u8;
                }
                let dest_alpha = u32::from(pixels[offset + 3]);
                pixels[offset + 3] = (sa + (dest_alpha * inv + 127) / 255).min(255) as u8;
            }
        }
    }
}

#[cfg(not(any(
    windows,
    target_os = "android",
    target_os = "linux",
    target_os = "macos"
)))]
mod unsupported {
    //! 其它未支持的目标（非 Windows / Linux / macOS / Android）只保留可编译的占位接口；
    //! 遇到 ASS / SSA 轨时在初始化处返回明确错误，播放器记录日志并继续播放无字幕视频。

    use std::sync::Arc;

    use eframe::egui::ColorImage;

    pub(in super::super) struct UnsupportedAssRenderer;

    impl UnsupportedAssRenderer {
        pub(in super::super) fn new(
            width: u32,
            height: u32,
            _play_res: (u32, u32),
            _fonts: &[Vec<u8>],
        ) -> Result<Self, String> {
            Err(format!(
                "当前平台未接入 libass，暂不支持 ASS/SSA 字幕渲染（{width}x{height}）"
            ))
        }

        pub(in super::super) fn render_script(
            &mut self,
            _script_text: &str,
            _at_ms: i64,
        ) -> Result<Arc<ColorImage>, String> {
            Err("当前平台未接入 libass，暂不支持 ASS/SSA 字幕渲染".into())
        }
    }
}

#[cfg(target_os = "android")]
pub(super) use android_libass::AndroidLibassRenderer as AssRenderer;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(super) use libass::LibassRenderer as AssRenderer;
#[cfg(not(any(
    windows,
    target_os = "android",
    target_os = "linux",
    target_os = "macos"
)))]
pub(super) use unsupported::UnsupportedAssRenderer as AssRenderer;
