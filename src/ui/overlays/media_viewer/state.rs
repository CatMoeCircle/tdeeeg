//! 媒体查看器状态：视频/图片视图快照、动作枚举、交互状态与共享常量。

use eframe::egui::{self, Vec2};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub(super) const IDLE_TIMEOUT: Duration = Duration::from_secs(3);
/// 视频画面缩放下限：1.0 = 适配窗口（不缩小，避免四周露出黑框）。
pub(super) const MIN_VIDEO_ZOOM: f32 = 1.0;
/// 视频画面缩放上限：3.0 倍。
pub(super) const MAX_VIDEO_ZOOM: f32 = 3.0;
pub(super) const SPEED_OPTIONS: [f64; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
/// 顶部信息卡正文展开 / 收起动画时长（秒）。
pub(super) const HEADER_EXPAND_TIME: f32 = 0.2;

pub(super) fn ui_hold() -> bool {
    static HOLD: OnceLock<bool> = OnceLock::new();
    *HOLD.get_or_init(|| std::env::var_os("TD_MEDIA_UI_HOLD").is_some())
}

/// 视频画质菜单里的一档。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quality {
    /// 0 = 主文件（原画）；其它值 = alternative video 的 TDLib file_id。
    pub id: i64,
    pub label: String,
    /// 展示用解码器名（H.264 / H.265 / AV1 …）；空串 = 未知，不画气泡。
    pub codec: String,
    /// 文件大小（字节）；0 = 未知。
    pub size: u64,
}

#[derive(Clone)]
pub struct View {
    /// 消息内容（媒体说明文字）：显示在顶部信息卡主标题，默认折叠一行、可展开滚动。
    pub caption: String,
    pub video: bool,
    /// Android 平台标记（app 层按 `cfg!(target_os = "android")` 填）：点击视频画面与点空白
    /// 一样只切控制 UI 显隐（不切播放 / 暂停），双击不再切全屏。桌面为 false 保持原行为；
    /// 单独做成字段也让桌面单测能覆盖 Android 分支。
    pub android: bool,
    pub playing: bool,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub buffering: i32,
    pub error: Option<String>,
    pub video_size: Option<(i32, i32)>,
    pub volume: f32,
    pub rate: f64,
    pub frame: Option<egui::TextureHandle>,
    /// Android：视频走 MediaCodec 直出，画面是外部纹理（frame 为 None，尺寸看 video_size）。
    pub gpu: bool,
    /// 直出表面是否已经有本会话的新帧；false 时不能画外部纹理，避免沿用上一支视频的残影。
    pub gpu_frame_ready: bool,
    /// 桌面 HDR 视频：画面由独立 wgpu 窗口呈现，egui 不再上传 / 绘制 CPU 纹理。
    pub hdr_wgpu: bool,
    /// 独立 wgpu 窗口是否已经收到过本会话的首帧（首帧前仍显示加载状态）。
    pub hdr_frame_ready: bool,
    /// 可选画质；只有一档（或空）时只展示标签、不弹菜单。
    pub qualities: Vec<Quality>,
    /// 当前画质 id（0 = 原画）。
    pub quality_id: i64,
    /// TDLib 流式下载百分比（首帧前的缓冲进度）；None = 未知。
    pub load_percent: Option<i32>,
    /// 已缓存区间（0..1，按文件字节折算）：进度条上的灰色缓存段。
    pub buffered: Vec<(f32, f32)>,
    /// 正在等数据（seek 后重新缓冲、播放中网络卡住）；有画面时也画加载指示器。
    pub loading: bool,
    pub index: usize,
    pub total: usize,
    /// 用户在设置里选的加载指示器样式：首帧 / 缓冲等待时用同一套观感。
    pub loading_style: crate::settings::LoadingStyle,
    /// 控制条样式（外观页「视频播放器样式」）。
    pub style: crate::settings::appearance::VideoPlayerStyle,
    /// 文件里的音轨数量（GStreamer playbin n-audio）。>1 时沉浸样式才显示音轨按钮。
    pub audio_tracks: usize,
    /// 文件里的字幕轨数量（playbin n-text）。>0 时才显示字幕按钮。
    pub subtitle_tracks: usize,
    /// 音频 / 字幕轨显示名（长度可能小于轨数，缺失退回「音轨 N / 字幕 N」）。
    pub audio_labels: Vec<String>,
    pub subtitle_labels: Vec<String>,
    /// 当前字幕文本（纯文本降级：非 ASS 字幕 / ASS 渲染不可用时画在画面底部）。
    pub subtitle_text: Option<String>,
    /// ASS/SSA 原样渲染的叠加层纹理（含样式/位置/字体）；有它时优先画它、不画纯文本。
    pub subtitle_image: Option<egui::TextureHandle>,
    /// 当前字幕轨是 ASS/SSA。ASS 轨在叠加层尚未渲染时不能退回纯文本，否则会先闪一下
    /// 普通文字再跳到原样样式。
    pub subtitle_is_ass: bool,
    /// 当前音轨下标（0 = 第一条）。
    pub audio_index: i32,
    /// 当前字幕轨下标；-1 = 关闭字幕。
    pub subtitle_index: i32,
    /// 顶部信息卡副标题：发送时间 · 文件大小 · 分辨率（空串则不画副标题）。
    pub meta: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Close,
    Toggle,
    /// 进度条松手后的目标位置（0..=1）；拖动过程不发这个动作。
    Seek(f32),
    Volume(f32),
    Mute,
    Rate(f64),
    /// 切换到某档画质（0 = 原画）。
    Quality(i64),
    Fullscreen(bool),
    /// Android 视频查看器的旋转按钮：切换竖屏 / 横屏（桌面不发）。
    Rotate,
    Previous,
    Next,
    Retry,
    /// 切换音轨（playbin current-audio）。
    AudioTrack(i32),
    /// 切换字幕轨（playbin current-text；-1 = 关闭）。
    SubtitleTrack(i32),
}

#[derive(Debug, Clone)]
pub struct ViewerState {
    pub ui_visible: bool,
    pub speed_menu: bool,
    /// 画质菜单展开时同样不能自动隐藏控制条（uiVisible 守卫）。
    pub quality_menu: bool,
    /// 沉浸样式的音轨菜单展开。
    pub audio_menu: bool,
    /// 沉浸样式的字幕轨菜单展开。
    pub subtitle_menu: bool,
    pub scrubbing: bool,
    /// 顶部信息卡正文（消息内容）是否展开；默认折叠为一行。
    pub header_expanded: bool,
    /// 顶部信息卡展开动画进度：0 = 折叠，1 = 完全展开（线性，绘制时走缓动）。
    pub(super) header_expand: f32,
    /// 拖动进度条时的预览落点（0..=1）；None = 没在拖。
    ///
    /// 拖动期间只改它（滑块与时间标签跟着指针走），不向后端下发 seek；
    /// 松手时才把最终落点作为一次跳转交给播放器。
    scrub_ratio: Option<f32>,
    pub fullscreen: bool,
    /// 视频画面缩放倍数：1.0 = 适配窗口（沉浸样式右侧的放大 / 缩小按钮）。
    pub zoom: f32,
    pub(super) last_interaction: Option<Instant>,
}

impl Default for ViewerState {
    fn default() -> Self {
        Self {
            ui_visible: false,
            speed_menu: false,
            quality_menu: false,
            audio_menu: false,
            subtitle_menu: false,
            scrubbing: false,
            header_expanded: false,
            header_expand: 0.0,
            scrub_ratio: None,
            fullscreen: false,
            zoom: MIN_VIDEO_ZOOM,
            last_interaction: None,
        }
    }
}

impl ViewerState {
    pub fn open(&mut self) {
        // Seed the idle timer on open. With `None` the auto-hide condition could
        // never become true until the user touched the viewer, so the controls
        // stayed on screen forever.
        *self = Self {
            ui_visible: true,
            last_interaction: Some(Instant::now()),
            ..Self::default()
        };
    }

    pub(super) fn touch(&mut self) {
        self.ui_visible = true;
        self.last_interaction = Some(Instant::now());
    }

    /// 点击空白处收起控制面板：只隐藏面板，不关闭查看器、不改变播放状态、不退出全屏。
    /// 再次点击空白由 `touch` 唤回；展开的信息卡正文一并折叠，下次唤出回到默认折叠态。
    pub(super) fn hide_ui(&mut self) {
        self.ui_visible = false;
        self.close_menus();
        self.header_expanded = false;
        self.last_interaction = None;
    }

    /// 点画面 / 空白处的显隐切换：帧开始时面板可见，则先收展开的菜单与信息卡正文
    /// （面板保留，免得同一次点击把整块控制条也一起藏掉），干净的可见面板再点就整块隐藏；
    /// 面板隐藏时点击只负责唤回。Android 点视频画面与点空白共用这一套逻辑。
    pub(super) fn click_ui_toggle(&mut self, was_visible: bool) {
        if was_visible {
            if self.menu_open() || self.header_expanded {
                self.close_menus();
                self.header_expanded = false;
                self.touch();
            } else {
                self.hide_ui();
            }
        } else {
            self.touch();
        }
    }

    /// 任一弹出菜单展开：控制条不能自动隐藏。
    pub(super) fn menu_open(&self) -> bool {
        self.speed_menu || self.quality_menu || self.audio_menu || self.subtitle_menu
    }

    /// 关闭除指定菜单外的其它弹出菜单（同一时刻只开一个）。
    /// 关闭全部弹出菜单。
    pub(super) fn close_menus(&mut self) {
        self.speed_menu = false;
        self.quality_menu = false;
        self.audio_menu = false;
        self.subtitle_menu = false;
    }

    /// 切换顶部信息卡正文的展开状态（展开 / 收起动画由 `advance_header_expand` 推进）。
    pub(super) fn toggle_header_expanded(&mut self) {
        self.header_expanded = !self.header_expanded;
    }

    /// 推进顶部信息卡展开 / 收起动画。`dt` 秒；返回是否仍在动画中（调用方继续要帧）。
    pub(super) fn advance_header_expand(&mut self, dt: f32) -> bool {
        let target = if self.header_expanded { 1.0 } else { 0.0 };
        if self.header_expand == target {
            return false;
        }
        let step = dt.clamp(0.0, 0.1) / HEADER_EXPAND_TIME;
        if self.header_expand < target {
            self.header_expand = (self.header_expand + step).min(target);
        } else {
            self.header_expand = (self.header_expand - step).max(target);
        }
        self.header_expand != target
    }

    /// 展开动画的缓动值（smoothstep 0→1）：卡片宽高、正文视口高度与箭头旋转都按它插值。
    pub(super) fn header_progress(&self) -> f32 {
        let t = self.header_expand.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// 进度条按下：从当前显示比例开始预览。
    pub(super) fn begin_scrub(&mut self, ratio: f32) {
        self.scrub_ratio = Some(ratio.clamp(0.0, 1.0));
    }

    /// 拖动中指针移动：只更新预览落点，不触发跳转。
    pub(super) fn update_scrub(&mut self, ratio: f32) {
        if self.scrub_ratio.is_some() {
            self.scrub_ratio = Some(ratio.clamp(0.0, 1.0));
        }
    }

    /// 松手：取走最终预览落点；没在拖返回 None。调用方据此发一次跳转。
    pub(super) fn finish_scrub(&mut self) -> Option<f32> {
        self.scrub_ratio.take()
    }

    /// 进度条此刻该画在哪：拖动中跟预览落点，否则跟真实播放位置。
    pub(super) fn timeline_ratio(&self, position_ms: i64, duration_ms: i64) -> f32 {
        match self.scrub_ratio {
            Some(ratio) => ratio,
            None if duration_ms > 0 => (position_ms as f32 / duration_ms as f32).clamp(0.0, 1.0),
            None => 0.0,
        }
    }

    /// 当前时间标签该显示的时间：拖动中显示预览落点对应的时间。
    pub(super) fn display_position_ms(&self, position_ms: i64, duration_ms: i64) -> i64 {
        match self.scrub_ratio {
            Some(ratio) if duration_ms > 0 => (duration_ms as f64 * ratio as f64).round() as i64,
            _ => position_ms,
        }
    }
}

/// 滚轮缩放：向上滚放大、向下滚缩小，结果夹在 1.0–3.0 倍。
///
/// 沉浸样式删掉了右下角的放大 / 缩小按钮，缩放改由滚轮完成（见 paint::show）。
pub(super) fn zoom_after_scroll(zoom: f32, scroll: f32) -> f32 {
    (zoom * (1.0 + scroll * 0.0015)).clamp(MIN_VIDEO_ZOOM, MAX_VIDEO_ZOOM)
}

impl View {
    /// 沉浸样式是否显示音轨按钮：只有文件里存在「多余轨」（>1）才有切换意义。
    pub fn shows_audio_tracks(&self) -> bool {
        self.audio_tracks > 1
    }

    /// 沉浸样式是否显示字幕轨按钮：文件自带字幕轨才出现（默认不占位）。
    pub fn shows_subtitle_tracks(&self) -> bool {
        self.subtitle_tracks > 0
    }
}

// ── Photo / image viewer ───────────────────────────────────────────────
//
// `show()` above is the video/audio overlay used by the current app controller and its
// `View`/`Action` shape is frozen for source compatibility. Photos use the additive
// `show_image` API below; the app integration task wires it from `open_media_message`.

/// Minimum image zoom: the photo is fitted to the stage and cannot shrink further.
pub const MIN_ZOOM: f32 = 1.0;
/// Maximum image zoom: 4x the fitted size.
pub const MAX_ZOOM: f32 = 4.0;

/// Photo viewer snapshot built by the app integration layer.
///
/// Integration contract:
/// - Open with [`ImageViewerState::open`] and call [`show_image`] every frame while the
///   overlay is open; it requests its own repaints.
/// - `texture`: decoded photo texture. Pass `None` while the TDLib download/decode is
///   in flight (a spinner is drawn) and keep polling `media_cache` until it resolves.
/// - `error`: media_cache/decode failure; a retry button emits [`ImageAction::Retry`]
///   and the caller re-requests that file.
/// - `index`/`total`: position inside the chat's photo playlist (same convention as
///   `View::index`/`View::total`). `total > 1` shows previous/next affordances.
/// - Forward [`ImageAction`]s to the player controller: `Close` closes the overlay,
///   `Previous`/`Next` switch playlist items, `Retry` re-requests the file, and
///   `Fullscreen` sends `egui::ViewportCommand::Fullscreen`.
#[derive(Clone)]
pub struct ImageView<'a> {
    /// File name / title shown at the top-left.
    pub title: &'a str,
    /// Message caption shown in the bottom card (empty = no card).
    pub caption: &'a str,
    /// Decoded photo; `None` while loading.
    pub texture: Option<&'a egui::TextureHandle>,
    /// Last media error; `Some` replaces the spinner with a retry affordance.
    pub error: Option<&'a str>,
    pub index: usize,
    pub total: usize,
    /// 用户在设置里选的加载指示器样式：等待下载 / 解码时用同一套观感。
    pub loading_style: crate::settings::LoadingStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageAction {
    Close,
    Previous,
    Next,
    Retry,
    Fullscreen(bool),
}

/// Photo viewer interaction state. The 3-second idle auto-hide and the keyboard
/// shortcuts mirror the video overlay so both viewers behave the same.
#[derive(Debug, Clone)]
pub struct ImageViewerState {
    pub ui_visible: bool,
    pub fullscreen: bool,
    /// 1.0 = fitted; clamped to [`MIN_ZOOM`]..=[`MAX_ZOOM`].
    pub zoom: f32,
    /// Pan offset in points, clamped so the stage never shows an empty edge.
    pub offset: Vec2,
    pub(super) last_interaction: Option<Instant>,
}

impl Default for ImageViewerState {
    fn default() -> Self {
        Self {
            ui_visible: true,
            fullscreen: false,
            zoom: MIN_ZOOM,
            offset: Vec2::ZERO,
            last_interaction: Some(Instant::now()),
        }
    }
}

impl ImageViewerState {
    pub fn open(&mut self) {
        *self = Self::default();
    }

    pub(super) fn touch(&mut self) {
        self.ui_visible = true;
        self.last_interaction = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::ViewerState;

    #[test]
    fn scrub_preview_follows_pointer_and_settles_once() {
        let mut state = ViewerState::default();
        assert_eq!(state.timeline_ratio(2_000, 10_000), 0.2);
        assert_eq!(state.display_position_ms(2_000, 10_000), 2_000);

        state.begin_scrub(0.2);
        state.update_scrub(0.75);
        // 预览阶段：滑块与时间跟着指针走，还没有结算。
        assert_eq!(state.timeline_ratio(2_000, 10_000), 0.75);
        assert_eq!(state.display_position_ms(2_000, 10_000), 7_500);

        // 松手：只结算一次；结算后滑块回到真实播放位置。
        assert_eq!(state.finish_scrub(), Some(0.75));
        assert_eq!(state.finish_scrub(), None);
        assert_eq!(state.timeline_ratio(2_000, 10_000), 0.2);
        assert_eq!(state.display_position_ms(2_000, 10_000), 2_000);
    }

    #[test]
    fn scrub_ratio_is_clamped_and_ignored_when_not_dragging() {
        let mut state = ViewerState::default();
        state.update_scrub(0.4);
        assert_eq!(state.finish_scrub(), None, "没按下时移动指针不进入拖动");

        state.begin_scrub(1.5);
        state.update_scrub(-0.25);
        assert_eq!(state.finish_scrub(), Some(0.0));

        state.begin_scrub(0.5);
        assert_eq!(state.timeline_ratio(0, 0), 0.5, "时长未知时仍按预览比例画");
        assert_eq!(state.display_position_ms(123, 0), 123);
    }

    #[test]
    fn header_expand_animates_between_collapsed_and_expanded() {
        let mut state = ViewerState::default();
        assert!(!state.header_expanded, "默认折叠");
        assert_eq!(state.header_progress(), 0.0);

        state.toggle_header_expanded();
        assert!(state.header_expanded);
        assert!(state.advance_header_expand(0.1), "半程还在动画中");
        assert!(
            (state.header_progress() - 0.5).abs() < 0.001,
            "smoothstep 半程 = 0.5"
        );
        assert!(!state.advance_header_expand(0.1), "0.2s 后动画结束");
        assert_eq!(state.header_progress(), 1.0);

        state.toggle_header_expanded();
        assert!(state.advance_header_expand(0.05), "收起也要动画");
        let mid = state.header_progress();
        assert!(mid > 0.0 && mid < 1.0);
        assert!(
            state.advance_header_expand(0.5),
            "dt 夹到 0.1s：一帧只走一半"
        );
        assert!(!state.advance_header_expand(0.1), "下一帧收起完成");
        assert_eq!(state.header_progress(), 0.0);
        assert!(!state.advance_header_expand(0.1), "已停稳不再要帧");
    }
}
