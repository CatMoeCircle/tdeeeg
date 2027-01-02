//! 播放器状态机：队列、播放/暂停/跳转、音量、循环、下载等待与右键菜单宿主。

use super::backend::RodioBackend;
use super::clamp_unit;
use super::types::{
    AudioBackend, AudioBackendEvent, AudioError, MusicContextAction, MusicDownload,
    MusicPlayerEvent, MusicTrack, RepeatMode,
};
use crate::tdlib::stream_source::ByteSource;
use crate::ui::components::icons;
use eframe::egui;
use eframe::egui::Pos2;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(super) struct TrackMenu {
    pub(super) menu: crate::ui::components::context_menu::ContextMenu,
    action: Rc<RefCell<Option<MusicContextAction>>>,
}

impl Default for TrackMenu {
    fn default() -> Self {
        Self {
            menu: crate::ui::components::context_menu::ContextMenu::default(),
            action: Rc::new(RefCell::new(None)),
        }
    }
}

thread_local! {
    /// 播放列表右键菜单是纯 UI 临时状态（内含 `Rc<RefCell<…>>` 与 egui 菜单实例，不是 Send）。
    /// 放在 UI 线程的线程局部存储里：`MusicPlayerState` 本身因此可以跨线程停放给 Android
    /// 后台音乐 worker 使用（见 `background.rs`）。菜单只在 UI 帧里打开 / 消费，线程局部足够。
    static TRACK_MENU: RefCell<TrackMenu> = RefCell::new(TrackMenu::default());
}

/// 边下边播起播前要缓冲的头部字节数：够 Symphonia 探测容器头 / 首帧，又不至于等太久。
const STREAM_HEAD_BYTES: u64 = 512 * 1024;

/// App 注入的字节源工厂（file_id, size）→ TDLib 流式源；UI 层不直接依赖 file_stream 单例。
/// 工厂会被后台音乐 worker 的流式加载线程调用，所以闭包必须 Send + Sync（当前实现不捕获任何东西）。
pub type StreamFactory = Box<dyn Fn(i32, u64) -> Arc<dyn ByteSource> + Send + Sync>;

/// 正在后台等待头部缓冲的流式曲目。outcome 由等待线程写入，tick 在主线程取走。
struct PendingStream {
    file_id: i32,
    message_id: i64,
    track_index: usize,
    start: Duration,
    source: Arc<dyn ByteSource>,
    outcome: Arc<Mutex<Option<Result<(), String>>>>,
}

/// egui 主线程持有的播放器状态；音频解码/输出线程由 rodio/cpal 管理。
pub struct MusicPlayerState {
    pub playlist: Vec<MusicTrack>,
    pub index: Option<usize>,
    pub playing: bool,
    /// 已交给后台解码线程、还没拿到加载成功结果。期间按钮显示准备中，重复点击不会重建后端。
    pub preparing: bool,
    pub position: Duration,
    pub duration: Duration,
    pub volume: f32,
    pub previous_volume: f32,
    pub repeat: RepeatMode,
    pub download: Option<MusicDownload>,
    pub download_progress: Option<f32>,
    pub last_error: Option<AudioError>,

    backend: Box<dyn AudioBackend>,
    events: VecDeque<MusicPlayerEvent>,
    /// 下载完成后是否自动开播。等待期间 playing=false，但意图仍保留。
    pub autoplay_pending: bool,
    /// MusicPlayerOverlay 是否展开；关闭覆盖层不会停止播放。
    pub overlay_open: bool,
    /// 覆盖层每次打开递增：窄屏收起态与收起动画按它隔离，重开一定从展开态开始。
    overlay_session: u64,
    pub(super) ended_armed: bool,
    shuffle_seed: u64,
    stream: Option<PendingStream>,
    stream_factory: Option<StreamFactory>,
    /// 已经交给后端流式解码的 file_id：用于读 TDLib 缓冲进度、并在切歌时取消残留窗口。
    streaming_file: Option<i32>,
    /// 流式缓冲进度（0..=1）；tick 每帧刷新一次，绘制时不再抢 file_stream 的锁。
    stream_buffered: f32,
}

impl MusicPlayerState {
    pub fn new(backend: Box<dyn AudioBackend>) -> Self {
        Self {
            playlist: Vec::new(),
            index: None,
            playing: false,
            preparing: false,
            position: Duration::ZERO,
            duration: Duration::ZERO,
            volume: 0.8,
            previous_volume: 0.8,
            repeat: RepeatMode::None,
            download: None,
            download_progress: None,
            last_error: None,
            backend,
            events: VecDeque::new(),
            autoplay_pending: false,
            overlay_open: false,
            overlay_session: 0,
            ended_armed: false,
            shuffle_seed: 0x4d59_5df4_d0f3_3173,
            stream: None,
            stream_factory: None,
            streaming_file: None,
            stream_buffered: 0.0,
        }
    }

    pub fn try_default() -> Result<Self, AudioError> {
        Ok(Self::new(Box::new(RodioBackend::new()?)))
    }

    pub fn remove_from_playlist(&mut self, index: usize) {
        if index >= self.playlist.len() {
            return;
        }
        let removing_current = self.index == Some(index);
        self.playlist.remove(index);
        if self.playlist.is_empty() {
            self.stop();
            self.index = None;
            self.overlay_open = false;
            return;
        }
        match self.index {
            Some(current) if current > index => self.index = Some(current - 1),
            Some(current) if current == index => {
                self.index = Some(index.min(self.playlist.len() - 1));
                self.autoplay_pending = true;
                self.start_current();
            }
            _ => {}
        }
        if removing_current && self.index == Some(index) && !self.playing {
            self.resume();
        }
    }

    pub(super) fn open_track_menu(
        &mut self,
        ctx: &egui::Context,
        index: usize,
        track: &MusicTrack,
        point: Pos2,
    ) {
        use crate::ui::components::context_menu::{Menu, MenuItem};
        TRACK_MENU.with(|cell| {
            let mut host_guard = cell.borrow_mut();
            let host = &mut *host_guard;
            let mut menu = Menu::new().width(232.0);
            let action = Rc::clone(&host.action);
            *action.borrow_mut() = None;
            if track.chat_id != 0 && track.message_id != 0 {
                let action = Rc::clone(&action);
                let chat_id = track.chat_id;
                let message_id = track.message_id;
                menu = menu.item(
                    MenuItem::new(
                        crate::i18n::tr_owned("own.settings-misc.go_to_message"),
                        move || {
                            *action.borrow_mut() = Some(MusicContextAction::JumpToMessage {
                                chat_id,
                                message_id,
                            });
                        },
                    )
                    .icon(icons::Icon::Eye),
                );
            }
            if let Some(path) = track.local_path.clone() {
                if crate::ui::overlays::downloads::folder_reveal_supported(cfg!(
                    target_os = "android"
                )) {
                    let reveal_action = Rc::clone(&action);
                    let reveal_path = path.clone();
                    menu = menu.item(
                        MenuItem::new(crate::i18n::tr_owned("ShowInFolder"), move || {
                            *reveal_action.borrow_mut() =
                                Some(MusicContextAction::RevealFile { path: reveal_path });
                        })
                        .icon(icons::Icon::Folder),
                    );
                }
                let suggested = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("{}.mp3", track.title));
                let save_as_action = Rc::clone(&action);
                menu = menu.item(
                    MenuItem::new(crate::i18n::tr_owned("SaveAs"), move || {
                        *save_as_action.borrow_mut() = Some(MusicContextAction::SaveAs {
                            path,
                            suggested_name: suggested,
                        });
                    })
                    .icon(icons::Icon::Download),
                );
                if track.file_id > 0 && !track.profile_owned {
                    let save_profile_action = Rc::clone(&action);
                    let file_id = track.file_id;
                    let title = track.title.clone();
                    let performer = track.performer.clone();
                    let duration = track.duration.as_secs().min(i32::MAX as u64) as i32;
                    menu = menu.item(
                        MenuItem::new(
                            crate::i18n::tr_owned("own.common.save_to_my_profile"),
                            move || {
                                *save_profile_action.borrow_mut() =
                                    Some(MusicContextAction::SaveToProfile {
                                        file_id,
                                        title,
                                        performer,
                                        duration,
                                    });
                            },
                        )
                        .icon(icons::Icon::BookmarkPlus),
                    );
                }
            }
            if track.profile_owned && track.file_id > 0 {
                let action = Rc::clone(&action);
                let file_id = track.file_id;
                menu = menu.item(
                    MenuItem::new(
                        crate::i18n::tr_owned("own.common.remove_from_my_profile"),
                        move || {
                            *action.borrow_mut() =
                                Some(MusicContextAction::RemoveFromProfile { file_id });
                        },
                    )
                    .icon(icons::Icon::Trash2)
                    .danger(),
                );
            }
            if !menu.is_empty() {
                menu = menu.separator();
            }
            let action = Rc::clone(&action);
            menu = menu.item(
                MenuItem::new(
                    crate::i18n::tr_owned("own.settings-misc.remove_from_playlist"),
                    move || {
                        *action.borrow_mut() =
                            Some(MusicContextAction::RemoveFromPlaylist { index });
                    },
                )
                .icon(icons::Icon::Trash2)
                .danger(),
            );
            host.menu.open_at(ctx, menu, point);
        });
    }

    pub(super) fn show_track_menu(&mut self, ctx: &egui::Context) -> Option<MusicContextAction> {
        TRACK_MENU.with(|cell| {
            let mut host_guard = cell.borrow_mut();
            let host = &mut *host_guard;
            host.menu.show(ctx);
            // 菜单项动作是 take_action 交给宿主执行的闭包，不会自己跑；播放器浮层是
            // egui::Modal，菜单层还必须每帧抬到它之上，否则会被全屏 backdrop 盖住。
            if let Some(run) = host.menu.take_action() {
                run();
            }
            host.menu.bring_to_front(ctx);
            let action = host.action.borrow_mut().take();
            drop(host_guard);
            action
        })
    }

    /// 播放列表右键菜单是否展开（展开时 Esc 先收菜单，不关播放器浮层）。
    pub fn track_menu_open(&self) -> bool {
        TRACK_MENU.with(|cell| cell.borrow().menu.is_open())
    }

    /// Android 系统返回键：收起播放列表右键菜单（不关播放器浮层）。
    pub fn close_track_menu(&mut self) {
        TRACK_MENU.with(|cell| {
            let mut host = cell.borrow_mut();
            host.menu.close();
            host.action.borrow_mut().take();
        });
    }
    pub fn current(&self) -> Option<&MusicTrack> {
        self.index.and_then(|index| self.playlist.get(index))
    }

    pub fn progress(&self) -> f32 {
        if self.duration.is_zero() {
            0.0
        } else {
            (self.position.as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0)
        }
    }

    pub fn position_seconds(&self) -> f32 {
        self.position.as_secs_f32()
    }

    pub fn duration_seconds(&self) -> f32 {
        self.duration.as_secs_f32()
    }

    pub fn downloading(&self) -> bool {
        self.download.is_some() || self.stream.is_some()
    }

    /// 没在下载或进度未知时返回 None；调用方可用 downloading 区分两者。
    pub fn download_fraction(&self) -> Option<f32> {
        if self.download.is_some() {
            self.download_progress
        } else {
            None
        }
    }

    /// 播放进度条里的缓存（缓冲）段比例（0..=1）：
    /// - 本地文件已完整落盘：整首都可秒跳，缓存段铺满轨道；
    /// - 当前曲目还在等 TDLib 下载：按已下载字节比例推进；进度未知时画 0，不伪造。
    /// 覆盖层和紧凑入口共用这一条规则，页面不要再各自判断 `local_path`。
    pub fn buffered_fraction(&self) -> f32 {
        let Some(track) = self.current() else {
            return 0.0;
        };
        if track.local_path.is_some() {
            return 1.0;
        }
        // 边下边播：缓存段按 TDLib 已下载的连续前缀算（tick 里每帧刷新一次）。
        if self.streaming_file.is_some() {
            return self.stream_buffered;
        }
        self.download_fraction().map(clamp_unit).unwrap_or(0.0)
    }

    pub fn wants_animation(&self) -> bool {
        self.playing || self.preparing || self.downloading()
    }

    /// 开始播放一组曲目；越界 index 收敛到最后一首，空列表不改变当前状态。
    pub fn play(&mut self, tracks: Vec<MusicTrack>, index: usize) {
        self.play_queue(tracks, index, true);
    }

    /// 聊天音频点击：进入统一播放器并显示紧凑入口，但不自动弹出覆盖层。
    pub fn play_inline(&mut self, tracks: Vec<MusicTrack>, index: usize) {
        self.play_queue(tracks, index, false);
    }

    fn play_queue(&mut self, tracks: Vec<MusicTrack>, index: usize, open_overlay: bool) {
        if tracks.is_empty() {
            return;
        }
        self.backend.stop();
        self.playlist = tracks;
        self.index = Some(index.min(self.playlist.len() - 1));
        self.last_error = None;
        self.autoplay_pending = true;
        self.overlay_open = open_overlay;
        if open_overlay {
            self.overlay_session = self.overlay_session.wrapping_add(1);
        }
        self.start_current();
    }

    /// 用服务端搜索结果替换队列；当前曲目仍在队列里时保持后端、进度和播放状态不变。
    pub fn replace_playlist(&mut self, mut tracks: Vec<MusicTrack>, selected_message_id: i64) {
        if tracks.is_empty() {
            return;
        }
        let current = self.current().cloned();
        if let Some(current) = current.as_ref() {
            if !tracks.iter().any(|track| track.same_identity(current)) {
                tracks.push(current.clone());
                tracks.sort_by_key(|track| track.message_id);
            }
        }
        self.playlist = tracks;
        let next_index = current
            .as_ref()
            .and_then(|current| {
                self.playlist
                    .iter()
                    .position(|track| track.same_identity(current))
            })
            .or_else(|| {
                self.playlist
                    .iter()
                    .position(|track| track.message_id == selected_message_id)
            })
            .unwrap_or(0);
        self.index = Some(next_index);
        if current.as_ref().is_some_and(|current| {
            self.playlist
                .get(next_index)
                .is_some_and(|track| track.same_identity(current))
        }) {
            return;
        }
        self.last_error = None;
        self.autoplay_pending = true;
        self.start_current();
    }

    /// 从播放列表选中一首并开始播放（手动选择/自动下一首共用）。
    pub fn select(&mut self, index: usize) {
        if index >= self.playlist.len() {
            return;
        }
        self.backend.stop();
        self.index = Some(index);
        self.last_error = None;
        self.autoplay_pending = true;
        self.start_current();
    }

    pub fn toggle_play(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        if self.index.is_none() {
            self.autoplay_pending = true;
            self.select(0);
            return;
        }
        // 准备中（等头部 / 建解码器）：点击只切换「完成后是否自动开播」的意图，
        // 绝不重建音频管线；重复点击不会叠出多条解码线程或设备流。
        if self.preparing {
            self.autoplay_pending = !self.autoplay_pending;
            self.playing = false;
            if self.autoplay_pending {
                self.backend.resume().ok();
            } else {
                self.backend.pause();
            }
            return;
        }
        // 下载等待期间没有可暂停的音频，点击不改变状态。
        if self.downloading() {
            return;
        }

        // 流式播放中：解码器已经在跑，但曲目没有 local_path；如果落进下面的「等下载」分支，
        // 点暂停会把当前流丢掉重新起播，所以这里单独处理暂停/继续。
        if self.streaming_file.is_some() {
            if !self.ended_armed {
                self.autoplay_pending = true;
                self.start_current_at(self.position);
                return;
            }
            self.playing = !self.playing;
            let result = if self.playing {
                self.backend.resume()
            } else {
                self.backend.pause();
                Ok(())
            };
            if let Err(error) = result {
                self.playing = false;
                self.fail(error);
            } else {
                self.last_error = None;
            }
            return;
        }

        let has_path = self
            .current()
            .is_some_and(|track| track.local_path.is_some());
        if !has_path {
            if self.current().is_some_and(|track| track.file_id > 0) {
                self.autoplay_pending = true;
                self.start_current();
            } else {
                self.fail(AudioError::new(
                    "missing local file",
                    "track has neither a local path nor a downloadable TDLib file_id",
                ));
            }
            return;
        }

        // 顺序模式停在最后一首后，再点播放应从当前位置重开；在末尾则从头开始。
        if !self.ended_armed {
            let start = if self.position >= self.duration {
                Duration::ZERO
            } else {
                self.position
            };
            self.autoplay_pending = true;
            self.start_current_at(start);
            return;
        }

        self.playing = !self.playing;
        let result = if self.playing {
            self.backend.resume()
        } else {
            self.backend.pause();
            Ok(())
        };
        if let Err(error) = result {
            self.playing = false;
            self.fail(error);
        } else {
            self.last_error = None;
        }
    }

    pub fn pause(&mut self) {
        if self.preparing {
            // 准备中暂停：取消自动开播，解码线程停着；等 Loaded 事件收掉准备态后保持暂停。
            self.autoplay_pending = false;
            self.backend.pause();
            return;
        }
        if self.playing {
            self.playing = false;
            self.backend.pause();
        }
    }

    pub fn resume(&mut self) {
        if !self.playing && !self.preparing && self.ended_armed && !self.downloading() {
            self.toggle_play();
        }
    }

    /// 系统媒体键 / 外部控制的「播放」：只表达播放意图，不把准备中的曲目反向取消。
    pub fn request_play(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        if self.preparing {
            self.autoplay_pending = true;
            self.playing = false;
            self.backend.resume().ok();
            return;
        }
        if !self.playing && !self.downloading() {
            self.toggle_play();
        }
    }

    /// 停止输出但保留列表和当前曲目。
    pub fn stop(&mut self) {
        self.playing = false;
        self.preparing = false;
        self.autoplay_pending = false;
        self.ended_armed = false;
        self.backend.stop();
        self.cancel_stream();
    }

    /// 手动下一首。One 模式重开当前曲；None 模式在最后一首停下且不发 Ended。
    pub fn next(&mut self) {
        let Some(current) = self.valid_index() else {
            return;
        };
        let next = match self.repeat {
            RepeatMode::None => {
                if current + 1 < self.playlist.len() {
                    current + 1
                } else {
                    self.stop_at_end();
                    return;
                }
            }
            RepeatMode::One => current,
            RepeatMode::All => (current + 1) % self.playlist.len(),
            RepeatMode::Shuffle => self.shuffle_target(current, false),
        };
        self.select(next);
    }

    /// 手动上一首。None 模式在第一首重开当前曲；One/All 模式环绕。
    pub fn prev(&mut self) {
        let Some(current) = self.valid_index() else {
            return;
        };
        let previous = match self.repeat {
            RepeatMode::None => current.saturating_sub(1),
            RepeatMode::One | RepeatMode::All => {
                (current + self.playlist.len() - 1) % self.playlist.len()
            }
            RepeatMode::Shuffle => self.shuffle_target(current, true),
        };
        self.select(previous);
    }

    /// 按 0..1 比例跳转；越界收敛到端点，NaN 按 0 处理。
    ///
    /// 后端跳转失败只上报错误、不停止播放：显示位置由 tick 每帧从后端同步，一次失败的拖动
    pub fn seek(&mut self, fraction: f32) {
        let fraction = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let position = Duration::from_secs_f32(fraction * self.duration.as_secs_f32());
        if self.preparing {
            // 解码线程还没打开完成：把目标位置交给后端排队，打开完成后由解码线程执行，
            // 期间 UI 线程不等待任何解码 / 网络读取。
            if let Err(error) = self.backend.seek(position) {
                self.last_error = Some(error.clone());
                self.events
                    .push_back(MusicPlayerEvent::PlaybackError(error));
                return;
            }
            self.position = position;
            return;
        }
        if self.ended_armed {
            if let Err(error) = self.backend.seek(position) {
                self.last_error = Some(error.clone());
                self.events
                    .push_back(MusicPlayerEvent::PlaybackError(error));
                return;
            }
            self.last_error = None;
        }
        // 未开播/等待下载时只更新显示位置；真正开播时由 start_current_at 应用。
        self.position = position;
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = clamp_unit(volume);
        if self.volume > 0.0 {
            self.previous_volume = self.volume;
        }
        self.backend.set_volume(self.volume);
    }

    pub fn toggle_mute(&mut self) {
        if self.volume > 0.0 {
            self.previous_volume = self.volume;
            self.volume = 0.0;
        } else {
            self.volume = if self.previous_volume > 0.0 {
                self.previous_volume
            } else {
                0.8
            };
        }
        self.backend.set_volume(self.volume);
    }

    pub fn set_repeat(&mut self, repeat: RepeatMode) {
        self.repeat = repeat;
    }

    pub fn cycle_repeat(&mut self) {
        self.repeat = self.repeat.next();
    }

    /// TDLib updateFile/file 下载完成回调。返回是否找到了同 file_id 的曲目。
    ///
    /// 非当前曲目的回调只缓存路径，不打断正在播放的曲目；当前等待曲目会清掉
    /// 下载态并按 autoplay_pending 自动开播。重复回调不会重复启动播放。
    pub fn on_file_downloaded(&mut self, file_id: i32, path: impl AsRef<Path>) -> bool {
        if file_id <= 0 {
            return false;
        }
        let path = path.as_ref().to_path_buf();
        let mut matched = false;
        for track in &mut self.playlist {
            if track.file_id == file_id {
                track.local_path = Some(path.clone());
                matched = true;
            }
        }
        if !matched {
            return false;
        }

        let waiting_current = self.index.is_some_and(|index| {
            self.playlist[index].file_id == file_id
                && self.download.is_some_and(|download| {
                    download.file_id == file_id && download.track_index == index
                })
        });
        if waiting_current {
            self.download = None;
            self.download_progress = None;
            if self.autoplay_pending {
                self.start_current();
            }
        }
        true
    }

    /// 下载失败只终止当前等待，不影响其它曲目或已经开始的播放。
    pub fn on_download_failed(&mut self, file_id: i32) -> bool {
        let Some(download) = self.download else {
            return false;
        };
        if download.file_id != file_id {
            return false;
        }
        self.download = None;
        self.download_progress = None;
        self.autoplay_pending = false;
        self.playing = false;
        self.fail(AudioError::new(
            "TDLib download failed",
            format!("file_id {file_id} did not finish downloading"),
        ));
        true
    }

    /// 更新 TDLib 当前等待文件的下载百分比；错误/非当前 file_id 返回 false。
    pub fn set_download_progress(
        &mut self,
        file_id: i32,
        downloaded_size: i64,
        expected_size: i64,
    ) -> bool {
        let Some(download) = self.download else {
            return false;
        };
        if download.file_id != file_id || expected_size <= 0 {
            return false;
        }
        let fraction = (downloaded_size.max(0) as f64 / expected_size as f64).clamp(0.0, 1.0);
        self.download_progress = Some(fraction as f32);
        true
    }

    /// 每帧调用：同步真实音频位置，并处理一次自然结束事件。
    pub fn tick(&mut self) -> Vec<MusicPlayerEvent> {
        self.poll_stream();
        // 解码线程异步回传的建流 / 失败 / 寻址结果；只处理当前曲目的事件（旧曲目停止后
        // 后端已丢弃它的 TrackControl，事件不会串到新曲目）。
        for event in self.backend.take_events() {
            self.handle_backend_event(event);
        }
        self.update_stream_buffered();
        if self.download.is_none() && self.ended_armed {
            self.position = self.backend.position();
            if self.backend.is_finished() {
                // 先 disarm，避免重复回调/重复 tick 产生重复事件。
                self.ended_armed = false;
                if let Some(track) = self.current() {
                    let index = self.index.unwrap_or(0);
                    self.events.push_back(MusicPlayerEvent::TrackEnded {
                        index,
                        file_id: track.file_id,
                        message_id: track.message_id,
                    });
                }
                self.handle_track_ended();
            }
        }
        self.drain_events()
    }

    fn handle_backend_event(&mut self, event: AudioBackendEvent) {
        match event {
            AudioBackendEvent::Loaded { duration } => {
                if !duration.is_zero() {
                    self.duration = duration;
                    if let Some(index) = self.valid_index() {
                        if let Some(track) = self.playlist.get_mut(index) {
                            track.duration = duration;
                        }
                    }
                }
                if self.preparing {
                    // 准备期间用户可能已经点了暂停 / 再次点击取消：autoplay_pending 是唯一意图。
                    // 为真才继续出声；否则解码线程保持暂停，准备态收掉后按钮显示播放。
                    self.preparing = false;
                    self.ended_armed = true;
                    if self.autoplay_pending {
                        self.playing = true;
                        self.backend.resume().ok();
                    } else {
                        self.playing = false;
                        self.backend.pause();
                    }
                }
            }
            AudioBackendEvent::Failed(error) => {
                self.preparing = false;
                // 流式解码中途失败：释放该曲目占用的 TDLib 窗口，避免状态停在「缓冲中」。
                self.cancel_stream();
                self.fail(error);
            }
            AudioBackendEvent::SeekFailed(error) => {
                // 与同步 seek 失败同口径：报错但不停止正在播放的音频，解码线程会回到原位置。
                self.last_error = Some(error.clone());
                self.events
                    .push_back(MusicPlayerEvent::PlaybackError(error));
            }
        }
    }

    pub fn drain_events(&mut self) -> Vec<MusicPlayerEvent> {
        self.events.drain(..).collect()
    }

    pub fn open_overlay(&mut self) {
        if !self.overlay_open {
            self.overlay_session = self.overlay_session.wrapping_add(1);
        }
        self.overlay_open = true;
    }

    /// 当前覆盖层会话号：窄屏 UI 用它隔离每次打开的收起记忆与动画。
    pub(super) fn overlay_session(&self) -> u64 {
        self.overlay_session
    }

    pub fn close_overlay(&mut self) {
        self.overlay_open = false;
    }

    /// 停止播放、清空列表并隐藏入口/覆盖层；保留音量和循环偏好。
    ///
    /// 只想收起覆盖层但保留播放走 [Self::close_overlay]；[Self::dismiss_overlay]
    /// 保留为“彻底关闭”的兼容入口。
    pub fn close(&mut self) {
        self.stop();
        self.playlist.clear();
        self.index = None;
        self.position = Duration::ZERO;
        self.duration = Duration::ZERO;
        self.download = None;
        self.download_progress = None;
        self.last_error = None;
        self.events.clear();
        self.overlay_open = false;
    }

    /// 彻底关闭播放器（兼容旧调用）：停止、清空并隐藏。覆盖层 X/遮罩/Esc
    /// 现在走 [Self::close_overlay]，只收起面板，不停止播放。
    pub fn dismiss_overlay(&mut self) {
        self.close();
        self.overlay_open = false;
    }

    fn valid_index(&self) -> Option<usize> {
        self.index.filter(|index| *index < self.playlist.len())
    }

    /// 注入流式字节源工厂；不注入（测试 / 无 TDLib）时只走整文件下载。
    pub fn set_stream_factory(&mut self, factory: StreamFactory) {
        self.stream_factory = Some(factory);
    }

    /// 尝试边下边播：后台线程等头部缓冲，避免在 UI 线程阻塞。返回 false 表示走整文件下载。
    fn begin_stream(
        &mut self,
        index: usize,
        file_id: i32,
        message_id: i64,
        size: u64,
        start: Duration,
    ) -> bool {
        if size == 0 {
            return false;
        }
        let Some(factory) = self.stream_factory.as_ref() else {
            return false;
        };
        let source = factory(file_id, size);
        let outcome = Arc::new(Mutex::new(None));
        let (head_source, head_outcome) = (Arc::clone(&source), Arc::clone(&outcome));
        let head = STREAM_HEAD_BYTES.min(size);
        let spawned = std::thread::Builder::new()
            .name("music-stream-head".into())
            .spawn(move || {
                let result = head_source
                    .wait_range(0, head)
                    .map_err(|error| error.to_string());
                if let Ok(mut slot) = head_outcome.lock() {
                    *slot = Some(result);
                }
            });
        if spawned.is_err() {
            return false;
        }
        self.stream = Some(PendingStream {
            file_id,
            message_id,
            track_index: index,
            start,
            source,
            outcome,
        });
        self.preparing = true;
        true
    }

    /// 头部缓冲就绪 → 交给后端流式解码；失败回退到整文件下载（不静默，V3）。
    fn poll_stream(&mut self) {
        let outcome = {
            let Some(pending) = self.stream.as_ref() else {
                return;
            };
            match pending.outcome.lock() {
                Ok(mut slot) => slot.take(),
                Err(_) => Some(Err("stream state poisoned".into())),
            }
        };
        let Some(outcome) = outcome else {
            return;
        };
        let Some(pending) = self.stream.take() else {
            return;
        };
        let still_current = self.valid_index() == Some(pending.track_index)
            && self
                .playlist
                .get(pending.track_index)
                .is_some_and(|track| track.file_id == pending.file_id);
        if !still_current {
            return;
        }
        let loaded = outcome.and_then(|()| {
            self.backend
                .load_stream(Arc::clone(&pending.source), pending.start, self.volume)
                .map_err(|error| error.to_string())
        });
        match loaded {
            Ok(_) => {
                // 流式音源已登记：后续缓冲进度与取消都按这个 file_id。
                // 解码线程仍在打开流 / 等头部，preparing 等 Loaded 事件再收，
                // 期间 playing 不置真，避免第一次点击就显示「正在播放」却没有声音。
                self.streaming_file = Some(pending.file_id);
                self.preparing = true;
                if self.autoplay_pending {
                    self.backend.resume().ok();
                } else {
                    self.backend.pause();
                }
            }
            Err(_) => {
                // 流式失败（格式不支持 seek / 超时）→ 退回整文件下载，下载完成后照常自动开播。
                self.streaming_file = None;
                self.stream_buffered = 0.0;
                self.preparing = false;
                self.download = Some(MusicDownload {
                    file_id: pending.file_id,
                    message_id: pending.message_id,
                    track_index: pending.track_index,
                });
            }
        }
    }

    /// 取消等待中 / 正在播的流，并释放它占用的 TDLib 下载窗口（切歌、停止、关闭都走这里）。
    fn cancel_stream(&mut self) {
        if let Some(pending) = self.stream.take() {
            pending.source.cancel();
        }
        if let Some(file_id) = self.streaming_file.take() {
            crate::tdlib::file_stream::shared().cancel(file_id);
        }
        self.preparing = false;
        self.stream_buffered = 0.0;
    }

    /// 刷新流式缓冲段：只认从 0 开始连续下载的部分。
    /// 拖动进度条后 TDLib 会把下载窗口挪走，非连续区间不能算「可秒跳」的缓存段。
    fn update_stream_buffered(&mut self) {
        let Some(file_id) = self.streaming_file else {
            self.stream_buffered = 0.0;
            return;
        };
        let total = self
            .current()
            .map(|track| u64::try_from(track.file_size).unwrap_or(0))
            .unwrap_or(0);
        if total == 0 {
            self.stream_buffered = 0.0;
            return;
        }
        let contiguous = crate::tdlib::file_stream::shared()
            .buffered_ranges(file_id)
            .into_iter()
            .find(|(start, _)| *start == 0)
            .map(|(_, end)| end)
            .unwrap_or(0);
        self.stream_buffered = clamp_unit(contiguous.min(total) as f32 / total as f32);
    }

    fn start_current(&mut self) {
        self.start_current_at(Duration::ZERO);
    }

    fn start_current_at(&mut self, start: Duration) {
        let Some(index) = self.valid_index() else {
            return;
        };
        let track = &self.playlist[index];
        let file_id = track.file_id;
        let message_id = track.message_id;
        let path = track.local_path.clone();
        let metadata_duration = track.duration;
        let file_size = u64::try_from(track.file_size).unwrap_or(0);
        // cancel_stream / 旧下载清理不能改写用户这一次「要播放还是保持暂停」的意图。
        let should_autoplay = self.autoplay_pending;

        self.backend.stop();
        if should_autoplay {
            self.backend.resume().ok();
        } else {
            self.backend.pause();
        }
        self.playing = false;
        self.ended_armed = false;
        self.download = None;
        self.download_progress = None;
        self.cancel_stream();
        self.position = start;
        self.duration = metadata_duration;
        self.last_error = None;
        self.autoplay_pending = should_autoplay;

        let Some(path) = path else {
            if file_id > 0 && self.begin_stream(index, file_id, message_id, file_size, start) {
                self.autoplay_pending = should_autoplay;
                // 边下边播：头部缓冲由后台线程等待，tick 里就绪后交给 rodio。
            } else if file_id > 0 {
                self.autoplay_pending = should_autoplay;
                self.preparing = false;
                self.download = Some(MusicDownload {
                    file_id,
                    message_id,
                    track_index: index,
                });
            } else {
                self.fail(AudioError::new(
                    "missing local file",
                    format!("track {index} has no local path and file_id is {file_id}"),
                ));
            }
            return;
        };

        self.preparing = true;
        match self.backend.load(&path, start, self.volume) {
            Ok(_) => {
                // 解码在后台线程进行，真实时长由 AudioBackendEvent::Loaded 回填；
                // 起播前保持 preparing，按钮显示加载指示器而不是假的暂停图标。
            }
            Err(error) => {
                self.preparing = false;
                self.fail(error);
            }
        }
    }

    fn handle_track_ended(&mut self) {
        let Some(current) = self.valid_index() else {
            self.stop_at_end();
            return;
        };
        match self.repeat {
            RepeatMode::One => self.start_current(),
            RepeatMode::All => self.select((current + 1) % self.playlist.len()),
            RepeatMode::Shuffle => {
                let next = self.shuffle_target(current, false);
                self.select(next);
            }
            RepeatMode::None => {
                if current + 1 < self.playlist.len() {
                    self.select(current + 1);
                } else {
                    self.stop_at_end();
                }
            }
        }
    }

    fn stop_at_end(&mut self) {
        self.playing = false;
        self.preparing = false;
        self.autoplay_pending = false;
        self.ended_armed = false;
        self.position = self.duration;
        self.backend.stop();
        self.cancel_stream();
    }

    fn fail(&mut self, error: AudioError) {
        self.playing = false;
        self.preparing = false;
        self.autoplay_pending = false;
        self.last_error = Some(error.clone());
        self.events
            .push_back(MusicPlayerEvent::PlaybackError(error));
    }

    /// 无额外 rand 依赖的确定性伪随机，避免随机模式立即选中当前曲。
    fn shuffle_target(&mut self, current: usize, backwards: bool) -> usize {
        let len = self.playlist.len();
        if len <= 1 {
            return 0;
        }
        self.shuffle_seed = if backwards {
            self.shuffle_seed
                .wrapping_sub(0x9e37_79b9_7f4a_7c15)
                .rotate_left(13)
        } else {
            self.shuffle_seed
                .wrapping_add(0x9e37_79b9_7f4a_7c15)
                .rotate_left(13)
        };
        let candidate = (self.shuffle_seed as usize) % len;
        if candidate == current {
            (current + 1) % len
        } else {
            candidate
        }
    }
}
