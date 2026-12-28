//! Native media playback controller: one active GStreamer session, TDLib
//! windowed Range transport, and an optional embedded video viewer.
use super::*;
use crate::store::message::{MediaContent, MediaType, MessageContent, MessageView};
use crate::store::profile::{MediaKind, MediaTile, ProfileTabKey};
use crate::tdlib::media::playback::{MediaSession, SessionKind};
use crate::ui::overlays::media_viewer::{AlbumMediaKind, ImageAlbum, ImageAlbumItem};
use eframe::egui::Ui;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Instant;

/// 消息内容里某个 file_id 的本地已下载路径（文件 / 媒体 / 语音 / 富文本块）。
fn message_local_path_for_file(message: &MessageView, file_id: i32) -> Option<PathBuf> {
    match &message.content {
        crate::store::message::MessageContent::File(item) => item.local_path.clone(),
        crate::store::message::MessageContent::Media(media) => media.local_path.clone(),
        crate::store::message::MessageContent::Voice(item) => item.local_path.clone(),
        crate::store::message::MessageContent::Rich(rich) => {
            crate::store::rich::find_local_file_path(&rich.blocks, file_id)
                .map(std::path::Path::to_path_buf)
        }
        _ => None,
    }
}

impl App {
    /// 本帧的自动下载策略快照（设置 → 数据和存储 → 自动下载）。
    ///
    /// 会话类别按当前打开的会话算：联系人私聊 / 私聊 / 频道 / 群组各一套开关。
    /// 判定本身在 `settings::auto_download`；这里只做「取设置 + 定类别」。
    pub(crate) fn auto_download_policy(&self) -> crate::ui::components::auto_gate::AutoPolicy {
        use crate::settings::auto_download::{self, AutoMediaKind};
        let category = self.selected_chat.and_then(|chat_id| {
            let chat = self.chats.get(chat_id)?;
            // 私聊里「对方是否在通讯录」决定联系人档还是私聊档。
            let is_contact = self.contacts.iter().any(|contact| contact.id == chat.id);
            Some(auto_download::AutoChatCategory::of_kind(
                chat.kind, is_contact,
            ))
        });
        crate::ui::components::auto_gate::AutoPolicy {
            category,
            photo: auto_download::switches(&self.settings, AutoMediaKind::Photo),
            video: auto_download::switches(&self.settings, AutoMediaKind::Video),
            file: auto_download::switches(&self.settings, AutoMediaKind::File),
        }
    }
}

/// 视频性能探针（`TD_MEDIA_PERF=1`）：挂在 media 子模块下，避免为了加一个 mod 去动 app.rs。
#[path = "media_perf.rs"]
pub(crate) mod media_perf;

/// 上一次 `tick_media` 的视频取帧结果，给 egui_ui 的帧率分档用：
/// 0 = 没有视频会话，1 = 有视频会话但本帧没拉到新帧，2 = 本帧拉到了新帧。
static VIDEO_TICK_STATE: AtomicU8 = AtomicU8::new(0);

/// 当前视频取帧状态（见 `VIDEO_TICK_STATE`）。
pub(crate) fn video_tick_state() -> u8 {
    VIDEO_TICK_STATE.load(Ordering::Relaxed)
}

/// 视频输出长边上限：窗口再大也够用，再高只是白白上传纹理、拖慢 UI 线程。
const MAX_VIDEO_OUTPUT: f32 = 1920.0;

/// 圆视频放大后的音量。对齐故事播放器的 0.7：圆视频是「凑近听」的补充信息，
/// 不需要和其他媒体一样满音量；未放大时固定 0。
const NOTE_VOLUME: f32 = 0.7;

/// 富文本图片查看器的一帧：一张图片的候选尺寸（全尺寸 → 缩略图）+ 说明文字。
///
/// 播放列表由点开的那条富消息现场收集（拼贴 / 幻灯片 / 单图都拍平成同一个序列），
/// 不落进 `ChatStore`：富消息的块顺序就是用户看到的顺序。
#[derive(Clone, Default)]
pub(super) struct RichPhotoEntry {
    pub candidates: Vec<crate::store::models::AvatarPhoto>,
    pub caption: String,
}

impl RichPhotoEntry {
    fn primary_file_id(&self) -> i32 {
        self.candidates
            .iter()
            .map(|photo| photo.file_id)
            .find(|id| *id > 0)
            .unwrap_or(0)
    }
}

/// 富文本视频 / 动图查看器的一帧：块自身的文件与展示元数据。
///
/// 富文本块没有独立的 message id；同一条富消息里的视频块按显示顺序组成播放列表，
/// 用 `file_id` 定位点中的条目。查看器顶部信息仍用所属消息的日期。
#[derive(Clone, Default)]
pub(super) struct RichVideoEntry {
    message_id: i64,
    file_id: i32,
    file_size: i64,
    local_path: Option<PathBuf>,
    file_name: String,
    width: i32,
    height: i32,
    animation: bool,
    caption: String,
}

impl RichVideoEntry {
    fn playable(&self) -> bool {
        self.file_id > 0 || self.local_path.is_some()
    }
}

/// 视频 / 音频查看器播放列表的一项：普通消息或富文本块里的媒体。
#[derive(Clone)]
pub(super) enum MediaPlaylistEntry {
    Message(i64),
    RichVideo(RichVideoEntry),
}

/// 相册缩略图带的一项（App 持有所有权数据，绘制前再投影成借用视图）。
#[derive(Clone)]
struct AlbumEntryOwned {
    message_id: i64,
    playlist_index: Option<usize>,
    photo: Option<crate::store::models::AvatarPhoto>,
    gradient: u8,
    kind: AlbumMediaKind,
    aspect_ratio: f32,
}

struct AlbumSnapshotOwned {
    group_id: i64,
    items: Vec<AlbumEntryOwned>,
}

fn message_album_id(message: &MessageView) -> i64 {
    if message.album_id != 0 {
        return message.album_id;
    }
    match &message.content {
        MessageContent::Media(media) => media.album_id,
        MessageContent::File(file) => file.album_id,
        _ => 0,
    }
}

fn album_entry_from_message(message: &MessageView, playlist: &[i64]) -> Option<AlbumEntryOwned> {
    let MessageContent::Media(media) = &message.content else {
        return None;
    };
    let kind = match media.media {
        MediaType::Photo => AlbumMediaKind::Photo,
        MediaType::Video | MediaType::Animation => AlbumMediaKind::Video,
        _ => return None,
    };
    let playlist_index = (kind == AlbumMediaKind::Photo)
        .then(|| playlist.iter().position(|id| *id == message.id))
        .flatten();
    if kind == AlbumMediaKind::Photo && playlist_index.is_none() {
        return None;
    }
    let aspect_ratio = if media.width > 0 && media.height > 0 {
        media.width as f32 / media.height as f32
    } else if kind == AlbumMediaKind::Photo {
        1.0
    } else {
        16.0 / 9.0
    };
    Some(AlbumEntryOwned {
        message_id: message.id,
        playlist_index,
        photo: media
            .photo
            .clone()
            .or_else(|| media.photo_full.clone())
            .or_else(|| {
                media
                    .local_path
                    .clone()
                    .map(|local_path| crate::store::models::AvatarPhoto {
                        id: message.id,
                        local_path: Some(local_path),
                        ..Default::default()
                    })
            }),
        gradient: message.accent,
        kind,
        aspect_ratio,
    })
}

/// 进入查看器全屏前窗口是否最大化（退出全屏后要恢复）。
///
/// 查看器全屏是独占的、根视口只有一个窗口，所以用单例原子量记状态，不必让每个调用点
/// 各存一份。
static VIEWER_RESTORE_MAXIMIZED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 切换媒体查看器全屏：最大化窗口先还原再切全屏，退出后恢复原最大化状态。
///
/// winit 的 `Fullscreen` 只切窗口样式，不清 `WS_MAXIMIZE`；窗口处于最大化时系统会把
/// 铺满显示器的 `SetWindowPos` 钳制到工作区，屏幕底部留出一条任务栏高度的空白（只有
/// 窗口态切全屏才正常）。所以进全屏前先发一次 `Maximized(false)`：winit 会走
/// `ShowWindow(SW_RESTORE)`，egui-winit 又按发送顺序同步执行同一批视口命令，还原之后
/// 才切全屏；退出全屏后把原来的最大化状态补回来。egui 的视口状态每帧从 winit 回读，
/// 命令生效后两边一致。
///
/// Windows 无边框窗口的阴影也要处理：`Fullscreen` 只切换全屏标记，不会清除启动时
/// 开启的 undecorated shadow；winit 的 `WM_NCCALCSIZE` 因而把客户区顶部下移 1px，
/// 透明窗口会透出桌面，形成全屏顶部亮线。`Decorations(false)` 会让 egui-winit 按当前
/// 全屏状态重设阴影；退出全屏后再发一次可恢复普通窗口阴影。
pub(super) fn set_viewer_fullscreen(ctx: &egui::Context, fullscreen: bool) {
    if fullscreen {
        let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
        VIEWER_RESTORE_MAXIMIZED.store(maximized, Ordering::Relaxed);
        if maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        }
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(fullscreen));
    if !fullscreen && VIEWER_RESTORE_MAXIMIZED.swap(false, Ordering::Relaxed) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
    }
    #[cfg(windows)]
    ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
}

/// 「够用就好」的视频输出尺寸：窗口物理像素与源码尺寸取小。
///
/// 4K60 视频按原分辨率在 CPU 上做 YUV→RGBA 转换实际只有 ~45fps，这是视频卡顿的
fn video_output_size(ui: &Ui, source: (i32, i32)) -> Option<(u32, u32)> {
    let (source_w, source_h) = source;
    if source_w <= 0 || source_h <= 0 {
        return None;
    }
    let stage = ui.ctx().viewport_rect().size() * ui.ctx().pixels_per_point();
    if stage.x < 16.0 || stage.y < 16.0 {
        return None;
    }
    let scale = (stage.x / source_w as f32)
        .min(stage.y / source_h as f32)
        .min(1.0)
        .min(MAX_VIDEO_OUTPUT / source_w.max(source_h) as f32);
    Some((
        even_dimension((source_w as f32 * scale).round() as u32),
        even_dimension((source_h as f32 * scale).round() as u32),
    ))
}

/// YUV 4:2:0 要求偶数尺寸；顺带保证至少 2px。
fn even_dimension(value: u32) -> u32 {
    (value & !1).max(2)
}

/// 查看器顶部信息卡的文件大小（1 位小数；未知 / 0 返回空串）。
fn media_size_label(bytes: i64) -> String {
    if bytes <= 0 {
        return String::new();
    }
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// 按窗口大小重协商视频输出尺寸（消息查看器与故事播放器共用）。
pub(crate) fn sync_video_output_size(ui: &Ui, session: &mut MediaSession) {
    let Some(target) = session
        .video_size
        .and_then(|source| video_output_size(ui, source))
    else {
        return;
    };
    session.set_output_size(target.0, target.1);
}

impl App {
    /// 回收圆视频会话（切会话 / 滚出视口 / 退出都会走到这里）。
    ///
    /// 快照不清空：`tick_note_media` 每帧都会按当前会话重写，会话没了自然写成 None
    /// （这里没有 `Context`，也不该越权去写别人帧里的数据）。
    pub(crate) fn stop_note_media(&mut self) {
        self.note_media = None;
        self.note_message = None;
        self.note_frame_texture = None;
        self.note_seek_preview = 0;
    }

    pub(crate) fn stop_media(&mut self) {
        self.media = None;
        crate::tdlib::media::hdr_wgpu::hide();
        // 直出表面是进程级复用的：会话丢掉后必须释放 SurfaceTexture 当前帧，
        // 否则下次打开别的视频时，首帧没到前还会画出上一支视频。
        #[cfg(target_os = "android")]
        crate::tdlib::media::android_surface::clear_current_frame();
        self.media_viewer_open = false;
        self.media_frame_texture = None;
        self.media_ass_texture = None;
        self.media_playlist.clear();
        self.media_playlist_index = 0;
        self.media_viewer_ui = Default::default();
        self.media_quality = 0;
        self.image_viewer_open = false;
        self.image_playlist.clear();
        self.image_playlist_index = 0;
        self.rich_image_playlist.clear();
        self.rich_image_index = 0;
        self.image_viewer_ui = Default::default();
        self.image_smoke = None;
        self.media_smoke_qualities.clear();
        self.profile_viewer_chat = None;
    }

    /// 从后台回到前台（Android，`app_lifecycle::take_resumed`）：把切后台时被打断的
    /// FFmpeg 会话（全屏查看器 / 圆视频 / 视频故事）落到暂停态。
    ///
    /// 后台那一刻共享时钟与音频输出已经停住（见 `app_lifecycle::on_background`）：
    /// 音频不再出声、时钟不再前进、解码线程阻塞等命令。这里补上 `MediaSession`
    /// 自己的状态，用户回来看到的是暂停住的画面（播放键显示为「播放」），点一下才续播；
    /// 故事是自动连播的，还要把 `story_viewer.paused` 置上，否则 tick 会把它重新 toggle 起来。
    pub(crate) fn pause_media_after_background(&mut self) {
        if let Some(session) = self.media.as_mut() {
            session.pause_if_backgrounded();
        }
        if let Some(session) = self.note_media.as_mut() {
            session.pause_if_backgrounded();
        }
        let mut story_paused = false;
        if let Some(playback) = self.story_media.as_mut() {
            story_paused = playback.pause_if_backgrounded();
        }
        if story_paused {
            self.story_viewer.paused = true;
        }
    }

    /// 直接按本地图片文件打开查看器（投票创建弹窗的媒体方块「图片」预览在用）。
    ///
    /// 与 `TD_PHOTO_SMOKE` 调试钩子共用同一条解码 / 缩放 / 全屏路径：`image_smoke`
    /// 是通用入口的载体，不是调试专用状态；底部说明文字由 `title` 决定，
    /// 关闭查看器时 `tick_image_smoke` 走 `stop_media` 回收。
    pub(crate) fn open_local_image(&mut self, path: &Path, title: &str) {
        self.stop_media();
        self.image_smoke = Some(path.to_path_buf());
        self.image_smoke_caption = title.to_string();
        self.image_viewer_open = true;
        self.image_viewer_ui.open();
    }

    /// 直接按本地视频文件打开消息查看器（投票创建弹窗的媒体方块「视频」预览在用）。
    ///
    /// 复用 `start_media` 的本地文件分支：不建 TDLib 下载、不占 `file_id`，
    /// `viewer = true` 让视频走带控制条的查看器；失败提示由 `start_media` 内部 toast。
    pub(crate) fn open_local_video(&mut self, path: &Path, title: &str) {
        // 会话只把 message.id 当来源标识（回跳消息用），本地预览没有消息，用 0 占位。
        let message = MessageView {
            id: 0,
            ..Default::default()
        };
        // 先回收上一条会话 / 图片查看器，保证点视频时屏幕上只剩这个视频查看器。
        self.stop_media();
        self.start_media(
            SessionKind::Video,
            &message,
            title.to_string(),
            0,
            0,
            Some(path),
            true,
        );
    }

    pub(crate) fn open_media_message(&mut self, message_id: u64) {
        self.profile_viewer_chat = None;
        self.open_media_message_in_scope(message_id);
    }

    /// 在当前查看器作用域里打开消息：普通会话 / 评论线程，或已设置好的资料页缓存。
    fn open_media_message_in_scope(&mut self, message_id: u64) {
        let Some(message) = self.viewer_message(message_id as i64) else {
            return;
        };
        // 故事消息：走故事查看器，不占用图片 / 视频查看器。
        if let MessageContent::Media(media) = &message.content {
            if media.media == MediaType::Story {
                if let Some(story) = media.story.as_ref() {
                    self.open_story_from_message(
                        message_id,
                        story.poster_chat_id,
                        story.story_id,
                    );
                } else {
                    eprintln!("[story] 消息 {message_id} 缺少 story 字段，无法打开");
                    crate::ui::components::toast::error(crate::i18n::tr_owned(
                        "own.message.story_unavailable",
                    ));
                }
                return;
            }
        }
        // 图片走独立的图片查看器（缩放/平移/上一张/下一张），不占用 GStreamer 会话。
        if matches!(&message.content, MessageContent::Media(media) if media.media == MediaType::Photo)
        {
            self.open_image_message(message_id);
            return;
        }
        let is_viewer_media = matches!(&message.content, MessageContent::Media(media) if matches!(media.media, crate::store::message::MediaType::Video | crate::store::message::MediaType::Animation))
            || matches!(&message.content, MessageContent::Voice(item) if item.video_note);
        if is_viewer_media && self.profile_viewer_chat.is_none() {
            // 只放能真正打开的消息：没有 file_id 也没有本地文件的视频，点进去只会
            // 报「媒体文件信息不完整」并把查看器关掉（真实频道里存在这种消息）。
            self.media_playlist = self
                .viewer_scope_ids(|message| match &message.content {
                    MessageContent::Media(media) => {
                        matches!(media.media, MediaType::Video | MediaType::Animation)
                            && (media.file_id > 0 || media.local_path.is_some())
                    }
                    MessageContent::Voice(item) => {
                        item.video_note && (item.file_id > 0 || item.local_path.is_some())
                    }
                    _ => false,
                })
                .into_iter()
                .map(MediaPlaylistEntry::Message)
                .collect();
            self.media_playlist_index = self
                .media_playlist
                .iter()
                .position(
                    |entry| matches!(entry, MediaPlaylistEntry::Message(id) if *id == message.id),
                )
                .unwrap_or(0);
        }
        self.start_media_message_viewer(&message);
    }

    fn start_media_message_viewer(&mut self, message: &MessageView) {
        match &message.content {
            MessageContent::Media(media)
                if matches!(
                    media.media,
                    crate::store::message::MediaType::Video
                        | crate::store::message::MediaType::Animation
                ) =>
            {
                if std::env::var_os("TD_TRACE").is_some() {
                    eprintln!(
                        "[media] video alternatives={} size={}x{}",
                        media.alternative_videos.len(),
                        media.width,
                        media.height
                    );
                }
                let title = if media.caption.trim().is_empty() {
                    "AttachVideo".to_owned()
                } else {
                    media.caption.clone()
                };
                self.start_media(
                    SessionKind::Video,
                    message,
                    title,
                    media.file_id,
                    media.file_size.max(0) as u64,
                    media.local_path.as_deref(),
                    true,
                );
                if media.width > 0 && media.height > 0 {
                    if let Some(session) = self.media.as_mut() {
                        session.video_size = Some((media.width, media.height));
                    }
                }
            }
            MessageContent::Voice(item) if item.video_note => {
                self.start_media(
                    SessionKind::Video,
                    message,
                    "AttachRound".to_owned(),
                    item.file_id,
                    item.file_size.max(0) as u64,
                    item.local_path.as_deref(),
                    true,
                );
                if let Some(session) = self.media.as_mut() {
                    session.video_size = Some((240, 240));
                }
            }
            MessageContent::File(item) if item.audio => {
                self.play_audio_message(message);
            }
            MessageContent::Voice(_item) => {
                self.play_audio_message(message);
            }
            _ => {}
        }
    }

    fn profile_viewer_tiles(&self, tab: ProfileTabKey) -> Vec<MediaTile> {
        let Some(data) = self.profile_page.as_ref() else {
            return Vec::new();
        };
        match tab {
            ProfileTabKey::Media => data.media.clone(),
            ProfileTabKey::Gifs => data
                .media
                .iter()
                .filter(|tile| tile.kind == MediaKind::Gif)
                .cloned()
                .collect(),
            _ => Vec::new(),
        }
    }

    /// 资料页媒体格直接打开查看器：不切换会话、不请求聊天历史，播放列表沿用当前标签顺序。
    pub(crate) fn open_profile_media(&mut self, tab: ProfileTabKey, index: usize) {
        let tiles = self.profile_viewer_tiles(tab);
        let Some(tile) = tiles.get(index).cloned() else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_media_can_t_be_opened_right_now",
            ));
            return;
        };
        let page_chat = self
            .profile_page
            .as_ref()
            .and_then(|data| data.chat_id)
            .or(self.profile_media_chat);
        let Some(chat_id) = tile.chat_id.or(page_chat) else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_media_can_t_be_opened_right_now",
            ));
            return;
        };
        let Some(message_id) = tile.message_id else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_media_can_t_be_opened_right_now",
            ));
            return;
        };
        let Some(message) = self.profile_viewer_message(chat_id, message_id) else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_media_can_t_be_opened_right_now",
            ));
            return;
        };

        if matches!(&message.content, MessageContent::Rich(_)) {
            match tile.kind {
                MediaKind::Photo => {
                    self.stop_media();
                    self.profile_viewer_chat = Some(chat_id);
                    self.open_rich_photo_in_scope(
                        message_id as u64,
                        tile.source_file_id.unwrap_or(0),
                    );
                    if !self.image_viewer_open {
                        self.profile_viewer_chat = None;
                        crate::ui::components::toast::error(crate::i18n::tr_owned(
                            "own.appdata.this_media_can_t_be_opened_right_now",
                        ));
                    }
                }
                MediaKind::Video | MediaKind::Gif => {
                    self.stop_media();
                    self.profile_viewer_chat = Some(chat_id);
                    let opened = self.open_rich_video_in_scope(
                        message_id as u64,
                        tile.source_file_id.unwrap_or(0),
                    );
                    if !opened {
                        self.profile_viewer_chat = None;
                    }
                }
            }
            return;
        }

        let MessageContent::Media(media) = &message.content else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_media_can_t_be_opened_right_now",
            ));
            return;
        };
        match media.media {
            MediaType::Photo => {
                let photo_playlist: Vec<i64> = tiles
                    .iter()
                    .filter_map(|item| {
                        if item.kind != MediaKind::Photo {
                            return None;
                        }
                        let item_chat = item.chat_id.unwrap_or(chat_id);
                        let item_id = item.message_id?;
                        let item_message = self.profile_viewer_message(item_chat, item_id)?;
                        matches!(
                            &item_message.content,
                            MessageContent::Media(media) if media.media == MediaType::Photo
                        )
                        .then_some(item_id)
                    })
                    .collect();
                let photo_index = photo_playlist
                    .iter()
                    .position(|id| *id == message_id)
                    .unwrap_or(0);
                self.stop_media();
                self.profile_viewer_chat = Some(chat_id);
                self.image_playlist = photo_playlist;
                self.image_playlist_index = photo_index;
                self.image_viewer_open = true;
                self.image_viewer_ui.open();
            }
            MediaType::Video | MediaType::Animation => {
                let video_playlist: Vec<i64> = tiles
                    .iter()
                    .filter_map(|item| {
                        if !matches!(item.kind, MediaKind::Video | MediaKind::Gif) {
                            return None;
                        }
                        let item_chat = item.chat_id.unwrap_or(chat_id);
                        let item_id = item.message_id?;
                        let item_message = self.profile_viewer_message(item_chat, item_id)?;
                        match &item_message.content {
                            MessageContent::Media(media)
                                if matches!(
                                    media.media,
                                    MediaType::Video | MediaType::Animation
                                ) && (media.file_id > 0 || media.local_path.is_some()) =>
                            {
                                Some(item_id)
                            }
                            _ => None,
                        }
                    })
                    .collect();
                let video_index = video_playlist
                    .iter()
                    .position(|id| *id == message_id)
                    .unwrap_or(0);
                self.stop_media();
                self.profile_viewer_chat = Some(chat_id);
                self.media_playlist = video_playlist
                    .into_iter()
                    .map(MediaPlaylistEntry::Message)
                    .collect();
                self.media_playlist_index = video_index;
                self.start_media_message_viewer(&message);
                if !self.media_viewer_open {
                    self.profile_viewer_chat = None;
                }
            }
            _ => {
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.appdata.this_media_can_t_be_opened_right_now",
                ));
            }
        }
    }

    /// 相册缩略图带点到视频项：在仍在后台的资料页里按消息 id 找到原媒体格并切换播放器。
    fn open_profile_album_item(&mut self, message_id: i64) {
        let Some(index) = self.profile_page.as_ref().and_then(|data| {
            data.media
                .iter()
                .position(|tile| tile.message_id == Some(message_id))
        }) else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_media_can_t_be_opened_right_now",
            ));
            return;
        };
        self.open_profile_media(ProfileTabKey::Media, index);
    }

    /// 当前查看消息所在相册的缩略图快照（仅同 album_id 的连续媒体，最多 21 项）。
    fn album_snapshot_for_message(&self, current: &MessageView) -> Option<AlbumSnapshotOwned> {
        let group_id = message_album_id(current);
        if group_id == 0 {
            return None;
        }
        let mut items = Vec::new();
        let mut seen = std::collections::HashSet::new();
        if let Some(chat_id) = self.profile_viewer_chat {
            let data = self.profile_page.as_ref()?;
            for tile in &data.media {
                if tile.album_id != group_id {
                    continue;
                }
                let Some(message_id) = tile.message_id else {
                    continue;
                };
                if !seen.insert(message_id) {
                    continue;
                }
                let Some(message) =
                    self.profile_viewer_message(tile.chat_id.unwrap_or(chat_id), message_id)
                else {
                    continue;
                };
                if message_album_id(&message) != group_id {
                    continue;
                }
                if let Some(entry) = album_entry_from_message(&message, &self.image_playlist) {
                    items.push(entry);
                }
            }
        } else {
            let mut push = |message: &MessageView| {
                if message_album_id(message) != group_id || !seen.insert(message.id) {
                    return;
                }
                if let Some(entry) = album_entry_from_message(message, &self.image_playlist) {
                    items.push(entry);
                }
            };
            if let Some(thread) = self.thread.as_ref() {
                push(&thread.root);
                for message in &thread.comments {
                    push(message);
                }
            } else {
                for message in &self.messages {
                    push(message);
                }
            }
        }
        if items.len() < 2 || !items.iter().any(|item| item.message_id == current.id) {
            return None;
        }
        if items.len() > 21 {
            let current_pos = items
                .iter()
                .position(|item| item.message_id == current.id)
                .unwrap_or(0);
            let start = current_pos.saturating_sub(10);
            let end = (start + 21).min(items.len());
            items = items[start..end].to_vec();
        }
        Some(AlbumSnapshotOwned { group_id, items })
    }

    /// 查看器作用域里的消息：评论线程打开时取线程（频道根帖 + 评论），否则取会话消息。
    ///
    /// 评论线程的媒体消息只存在于 `thread.comments` 里，会话消息表里没有；
    /// 查看器每帧按 id 回查时也必须走这里，否则线程里的图片一点开就被判「消息没了」关掉。
    pub(crate) fn viewer_message(&self, message_id: i64) -> Option<MessageView> {
        // 近期操作页的附带消息卡片用合成 id 挂在编辑页数据里：媒体查看器按它回查。
        if self.group_edit.open
            && self.group_edit.state.page == crate::ui::pages::profile_edit::GroupEditPage::EventLog
        {
            if let Some(message) = self
                .group_edit
                .data
                .event_log
                .iter()
                .filter_map(|row| row.message.as_deref())
                .find(|message| message.id == message_id)
            {
                return Some(message.clone());
            }
        }
        if let Some(chat_id) = self.profile_viewer_chat {
            return self.profile_viewer_message(chat_id, message_id);
        }
        if let Some(thread) = self.thread.as_ref() {
            if let Some(message) = thread
                .comments
                .iter()
                .find(|message| message.id == message_id)
            {
                return Some(message.clone());
            }
            if thread.root.id == message_id {
                return Some(thread.root.clone());
            }
        }
        self.messages
            .iter()
            .find(|message| message.id == message_id)
            .cloned()
    }

    /// 当前查看器作用域里的消息 id（播放列表用）：线程打开时按根帖 + 评论顺序，否则会话消息。
    fn viewer_scope_ids(&self, predicate: impl Fn(&MessageView) -> bool) -> Vec<i64> {
        if self.group_edit.open
            && self.group_edit.state.page == crate::ui::pages::profile_edit::GroupEditPage::EventLog
        {
            return self
                .group_edit
                .data
                .event_log
                .iter()
                .filter_map(|row| row.message.as_deref())
                .filter(|message| predicate(message))
                .map(|message| message.id)
                .collect();
        }
        if let Some(thread) = self.thread.as_ref() {
            let mut ids = Vec::with_capacity(thread.comments.len() + 1);
            if predicate(&thread.root) {
                ids.push(thread.root.id);
            }
            for message in &thread.comments {
                if predicate(message) {
                    ids.push(message.id);
                }
            }
            ids
        } else {
            self.messages
                .iter()
                .filter(|message| predicate(message))
                .map(|message| message.id)
                .collect()
        }
    }

    fn next_media_message(&mut self) {
        if self.media_playlist.is_empty() {
            return;
        }
        self.media_playlist_index = (self.media_playlist_index + 1) % self.media_playlist.len();
        let index = self.media_playlist_index;
        self.open_media_playlist_entry(index);
    }

    fn previous_media_message(&mut self) {
        if self.media_playlist.is_empty() {
            return;
        }
        self.media_playlist_index =
            (self.media_playlist_index + self.media_playlist.len() - 1) % self.media_playlist.len();
        let index = self.media_playlist_index;
        self.open_media_playlist_entry(index);
    }

    /// 查看器翻到播放列表第 index 项：普通消息与富文本视频块共用同一条切换入口。
    fn open_media_playlist_entry(&mut self, index: usize) {
        let Some(entry) = self.media_playlist.get(index).cloned() else {
            return;
        };
        match entry {
            MediaPlaylistEntry::Message(id) => {
                let Some(message) = self.viewer_message(id) else {
                    crate::ui::components::toast::error(crate::i18n::tr_owned(
                        "own.appdata.this_media_can_t_be_opened_right_now",
                    ));
                    return;
                };
                self.start_media_message_viewer(&message);
            }
            MediaPlaylistEntry::RichVideo(entry) => {
                self.start_rich_video_entry(&entry);
            }
        }
    }

    pub(crate) fn handle_media_action(
        &mut self,
        event: crate::ui::pages::message::media::MediaActionEvent,
    ) {
        match event {
            crate::ui::pages::message::media::MediaActionEvent::OpenFile { file_id, .. } => {
                let path = crate::store::media_files::get(file_id)
                    .or_else(|| {
                        self.messages
                            .iter()
                            .find_map(|message| message_local_path_for_file(message, file_id))
                    })
                    .or_else(|| {
                        self.group_edit
                            .data
                            .event_log
                            .iter()
                            .filter_map(|row| row.message.as_deref())
                            .find_map(|message| message_local_path_for_file(message, file_id))
                    });
                if let Some(path) = path {
                    // 与下载管理器同一个入口：风险文件先确认再打开。
                    self.open_local_file(path);
                } else {
                    crate::ui::components::toast::error("文件尚未下载");
                }
            }
            crate::ui::pages::message::media::MediaActionEvent::Download { file_id, .. }
            | crate::ui::pages::message::media::MediaActionEvent::Retry { file_id, .. } => {
                if file_id > 0 {
                    crate::ui::pages::message::media_cache::invalidate(file_id, None);
                    // 退避中的自动重试也立刻放行，否则「重试」图标点了要等退避到期才发请求。
                    self.queue.retry_download(file_id, self.clock);
                    self.queue
                        .request_download(file_id, Priority::High, self.clock);
                }
            }
            crate::ui::pages::message::media::MediaActionEvent::PauseDownload {
                file_id, ..
            } => {
                self.pause_media_download(file_id);
            }
            crate::ui::pages::message::media::MediaActionEvent::OpenSticker { set_id, .. } => {
                self.open_sticker_set(set_id);
            }
            crate::ui::pages::message::media::MediaActionEvent::PlayNote {
                message_id,
                file_id,
                muted,
            } => self.toggle_note_media(message_id, file_id, muted),
            crate::ui::pages::message::media::MediaActionEvent::NoteMuted {
                message_id: _,
                muted,
            } => self.set_note_muted(muted),
            crate::ui::pages::message::media::MediaActionEvent::NoteSeek { message_id, ratio } => {
                self.seek_note_media(message_id, ratio)
            }
        }
    }

    /// 暂停一条媒体下载（视频消息左上角卡片的「再点一次」）。
    ///
    /// 用 cancelDownloadFile 而不是 toggleDownloadIsPaused：后者只对「下载列表」
    /// （addFileToDownloads）里的文件有效，消息卡片走的是 downloadFile，调用会
    /// 得到 TDLib 错误回复且文件继续下载。取消后再次点击下载会从断点续传，
    /// 卡片同时回到下载图标。
    pub(crate) fn pause_media_download(&mut self, file_id: i32) {
        if file_id <= 0 {
            return;
        }
        if let Some(request) = self.queue.cancel_download(file_id) {
            self.send(request);
            crate::ui::components::toast::info("已暂停下载");
        } else {
            crate::ui::components::toast::info("下载已完成或不在进行中");
        }
    }

    /// 圆视频点击：同一条消息在播就暂停 / 继续，换一条就重开会话。
    ///
    /// 会话固定静音 + 循环（语义）：消息流里自动出声会
    /// 打断用户，圆视频的音频本来就是「点开才听」的补充信息。
    pub(crate) fn toggle_note_media(&mut self, message_id: u64, file_id: i32, muted: bool) {
        if self.note_message == Some(message_id) {
            if let Some(session) = self.note_media.as_mut() {
                let result = if session.is_playing() {
                    session.pause()
                } else {
                    session.toggle()
                };
                if let Err(error) = result {
                    crate::ui::components::toast::error(error);
                }
                return;
            }
        }
        self.stop_note_media();
        let Some(message) = self.viewer_message(message_id as i64) else {
            crate::ui::components::toast::error("消息已不存在".to_owned());
            return;
        };
        let MessageContent::Voice(item) = &message.content else {
            return;
        };
        let size = item.file_size.max(0) as u64;
        // 同 start_media：消息快照没回写路径时查已完成下载登记表，圆视频也能本地播。
        let local_path = Self::local_media_path(file_id, item.local_path.as_deref());
        if file_id <= 0 && local_path.is_none() {
            // 既没有 TDLib 文件句柄、也没有落盘文件（历史残留 / 服务端没给）：
            // 给出可见反馈，不静默。本地已下载完成的消息不该走到这里。
            crate::ui::components::toast::error("圆视频文件信息不完整".to_owned());
            return;
        }
        let runtime = crate::paths::media_runtime_dir();
        let title = "AttachRound".to_owned();
        let result = match local_path {
            Some(path) => MediaSession::local(
                SessionKind::Video,
                message_id as i64,
                title,
                &path,
                &runtime,
            ),
            None => MediaSession::tdlib(
                SessionKind::Video,
                message_id as i64,
                title,
                file_id,
                size,
                &runtime,
            ),
        };
        match result {
            Ok(mut session) => {
                session.set_loop(true);
                let _ = session.set_volume(if muted { 0.0 } else { NOTE_VOLUME });
                self.note_media = Some(session);
                self.note_message = Some(message_id);
                self.note_frame_texture = None;
            }
            Err(error) => crate::ui::components::toast::error(error),
        }
    }

    /// 圆视频环形拖动跳转：只对「当前正在播的这条」生效（别的消息的环不该带偏会话）。
    ///
    /// 播放中 seek 完继续播；暂停时也允许定位，下一次播放从新位置开始
    /// （设置 `video.currentTime` 不改变 paused 状态）。
    pub(crate) fn seek_note_media(&mut self, message_id: u64, ratio: f32) {
        if self.note_message != Some(message_id) {
            return;
        }
        let Some(session) = self.note_media.as_mut() else {
            return;
        };
        let was_paused = !session.is_playing();
        if let Err(error) = session.seek_ratio(ratio.clamp(0.0, 1.0)) {
            crate::ui::components::toast::error(error);
            return;
        }
        if was_paused {
            // 暂停中拖动：seek 完先播两帧把画面推过来，再停回暂停态。
            // PAUSED 的 GStreamer 只预滚、不往 appsink 推帧，不播就看不到新画面
            // （设 currentTime 会立刻换帧，这里靠这两帧补）。
            let _ = session.toggle();
            self.note_seek_preview = 2;
        }
    }

    /// 圆视频静音开关（展开 / 收起圆盘时由 UI 发来）：只动当前圆视频会话的音量，
    /// 不碰查看器 / 音乐播放器——那两条会话有自己的音量。
    pub(crate) fn set_note_muted(&mut self, muted: bool) {
        let Some(session) = self.note_media.as_mut() else {
            return;
        };
        let _ = session.set_volume(if muted { 0.0 } else { NOTE_VOLUME });
    }

    pub(crate) fn play_audio_message(&mut self, message: &MessageView) {
        if matches!(&message.content, MessageContent::File(item) if item.audio) {
            self.play_chat_audio(message);
            return;
        }
        let MessageContent::Voice(item) = &message.content else {
            return;
        };
        if item.video_note {
            return;
        }
        let title = "SharedVoiceTab2".to_owned();
        let file_id = item.file_id;
        let size = item.file_size.max(0) as u64;
        let local_path = item.local_path.as_deref();
        if let Some(player) = self.music_player.as_mut() {
            player.stop();
        }
        self.start_media(
            SessionKind::Audio,
            message,
            title,
            file_id,
            size,
            local_path,
            false,
        );
    }

    pub(crate) fn toggle_audio_message(&mut self, message_id: u64) {
        if self.music_player.as_ref().is_some_and(|player| {
            player.current().is_some_and(|track| {
                track.chat_id != 0
                    && track.chat_id == self.selected_chat.unwrap_or(0)
                    && track.message_id == message_id as i64
            })
        }) {
            if let Some(player) = self.music_player.as_mut() {
                player.toggle_play();
            }
            return;
        }
        if self.media.as_ref().is_some_and(|session| {
            session.message_id == message_id as i64
                && session.source_key == message_id
                && session.kind == SessionKind::Audio
        }) {
            if let Some(session) = self.media.as_mut() {
                if let Err(error) = session.toggle() {
                    crate::ui::components::toast::error(error);
                }
            }
            return;
        }
        if let Some(media) = self
            .current_poll(message_id as i64)
            .and_then(|poll| poll.media.clone())
            .filter(|media| matches!(media.kind, crate::store::message::PollMediaKind::Audio))
        {
            self.play_poll_audio(message_id as i64, &media);
            return;
        }
        let Some(message) = self.viewer_message(message_id as i64) else {
            return;
        };
        self.play_audio_message(&message);
    }

    /// 富文本语音条：同一来源在播就暂停 / 继续，换一条就按真实文件重开会话。
    ///
    /// `source_key` 由富文本块的稳定 key 传入；一条消息可以有多条语音，不能只看
    /// `message_id`。启动失败 / 文件缺失走 toast，不给 UI 留下假的播放状态。
    pub(crate) fn toggle_rich_voice(&mut self, message_id: u64, source_key: u64, file_id: i32) {
        if let Some(session) = self.media.as_mut().filter(|session| {
            session.kind == SessionKind::Audio
                && session.message_id == message_id as i64
                && session.source_key == source_key
        }) {
            if let Err(error) = session.toggle() {
                crate::ui::components::toast::error(error);
            }
            return;
        }
        let Some(message) = self.viewer_message(message_id as i64) else {
            crate::ui::components::toast::error("消息已不存在");
            return;
        };
        let MessageContent::Rich(rich) = &message.content else {
            crate::ui::components::toast::error("语音已不存在");
            return;
        };
        let Some(voice) = crate::store::rich::find_voice(&rich.blocks, file_id) else {
            crate::ui::components::toast::error("语音已不存在");
            return;
        };
        if voice.file_id <= 0 && voice.local_path.is_none() {
            crate::ui::components::toast::error("语音文件信息不完整");
            return;
        }
        if let Some(player) = self.music_player.as_mut() {
            player.stop();
        }
        self.start_media(
            SessionKind::Audio,
            &message,
            "SharedVoiceTab2".to_string(),
            voice.file_id,
            voice.file_size.max(0) as u64,
            voice.local_path.as_deref(),
            false,
        );
        if let Some(session) = self.media.as_mut() {
            session.source_key = source_key;
        }
    }

    pub(crate) fn seek_audio_message(&mut self, message_id: u64, ratio: f32) {
        if let Some(player) = self.music_player.as_mut() {
            if player.current().is_some_and(|track| {
                track.chat_id != 0
                    && track.chat_id == self.selected_chat.unwrap_or(0)
                    && track.message_id == message_id as i64
            }) {
                player.seek(ratio);
                return;
            }
        }
        if let Some(session) = self.media.as_mut().filter(|session| {
            session.message_id == message_id as i64 && session.source_key == message_id
        }) {
            if let Err(error) = session.seek_ratio(ratio) {
                crate::ui::components::toast::error(error);
            }
        }
    }

    /// 播放器用的本地文件：消息快照里的路径优先，其次查「已完成下载」登记表。
    ///
    /// 消息视图只在消息到达时解析一次，TDLib 的 `updateFile` 不会回写其中的
    /// `file.local`：消息先到、之后才下载完的视频 / 圆视频，`media.local_path` 永远
    /// 是 `None`，查看器就会给一份已经在磁盘上的文件重新建流式会话（用户看到的是
    /// 「已下载的视频不能播放，又要再下一遍」）。所以两条来源都要查；两条都要求
    /// `is_file()`：TDLib 清理缓存 / 换账户后登记表里的旧路径可能已经失效。
    fn local_media_path(file_id: i32, explicit: Option<&Path>) -> Option<std::path::PathBuf> {
        Self::local_media_path_with(file_id, explicit, crate::store::media_files::get)
    }

    /// [Self::local_media_path] 的纯逻辑：显式路径优先，其次登记表；两条都必须真的是个
    /// 文件。登记表查询做成入参，单测不碰全局表（`store::media_files` 的用例会 clear 它）。
    fn local_media_path_with(
        file_id: i32,
        explicit: Option<&Path>,
        lookup: impl Fn(i32) -> Option<std::path::PathBuf>,
    ) -> Option<std::path::PathBuf> {
        if let Some(path) = explicit.filter(|path| path.is_file()) {
            return Some(path.to_path_buf());
        }
        if file_id > 0 {
            return lookup(file_id).filter(|path| path.is_file());
        }
        None
    }

    /// 画质切换时的本地文件来源：只有原画可以沿用消息里的主文件路径；
    /// 备用画质必须按它自己的 file_id 查下载登记表。
    fn quality_local_media_path_with(
        quality_id: i64,
        selected_file_id: i32,
        main_path: Option<&Path>,
        lookup: impl Fn(i32) -> Option<std::path::PathBuf>,
    ) -> Option<std::path::PathBuf> {
        let explicit = if quality_id == 0 { main_path } else { None };
        Self::local_media_path_with(selected_file_id, explicit, lookup)
    }

    fn start_media(
        &mut self,
        kind: SessionKind,
        message: &MessageView,
        title: String,
        file_id: i32,
        size: u64,
        local_path: Option<&Path>,
        viewer: bool,
    ) {
        self.media = None;
        crate::tdlib::media::hdr_wgpu::hide();
        self.media_viewer_open = false;
        self.media_frame_texture = None;
        self.media_ass_texture = None;
        self.media_viewer_ui = Default::default();
        self.media_quality = 0;
        let runtime = crate::paths::media_runtime_dir();
        // 旧会话已经丢掉：先把直出表面里的上一帧清掉，再给新会话挂表面。
        #[cfg(target_os = "android")]
        crate::tdlib::media::android_surface::clear_current_frame();
        // 全屏视频查看器走 MediaCodec 直出（4K 走 CPU 转换跟不上帧率，见
        // media/android_surface.rs）；圆视频 / 故事不请求，继续走 CPU 帧。
        #[cfg(target_os = "android")]
        if viewer && kind == SessionKind::Video {
            crate::tdlib::media::android_surface::request_next_session_surface();
        }
        // 本地已下载：直接播磁盘文件，不再重建流式会话（见 local_media_path）。
        let result = match Self::local_media_path(file_id, local_path) {
            Some(path) => MediaSession::local(kind, message.id, title, &path, &runtime),
            None => MediaSession::tdlib(kind, message.id, title, file_id, size, &runtime),
        };
        match result {
            Ok(mut session) => {
                if viewer && kind == SessionKind::Video {
                    session.set_loop(true);
                }
                let hdr_title = session.hdr_video().then(|| session.title.clone());
                self.media = Some(session);
                if let Some(title) = hdr_title {
                    crate::tdlib::media::hdr_wgpu::begin_session(&title);
                }
                self.media_viewer_open = viewer;
                if viewer {
                    self.media_viewer_ui.open();
                }
            }
            Err(error) => crate::ui::components::toast::error(error),
        }
    }

    /// 圆视频（messageVideoNote）就地播放：每帧取一帧上传贴图，并发布 UI 快照。
    ///
    /// 生命周期只看「消息还在不在视口里」：`voice::video_note` 每帧画到那条消息时
    /// 登记 id，滚出视口就不再登记 → 这里回收会话（圆视频滚出即停）。
    /// 返回本帧是否真的拉到了新帧（帧率分档用）。
    pub(crate) fn tick_note_media(&mut self, ui: &mut Ui) -> bool {
        use crate::ui::pages::message::video_note;
        let visible = video_note::take_visible(ui.ctx());
        if let Some(message_id) = self.note_message {
            if !visible.contains(&message_id) {
                self.stop_note_media();
            }
        }
        let mut pulled_new = false;
        if let Some(session) = self.note_media.as_mut() {
            for event in session.poll() {
                if let crate::tdlib::media::types::PlayerEvent::Error(message) = event {
                    // 环回 / 编解码失败不能静默：关掉会话并提示，消息回到「点击重播」。
                    crate::ui::components::toast::error(message);
                    self.note_media = None;
                    self.note_message = None;
                    self.note_frame_texture = None;
                    break;
                }
            }
            if let Some(session) = self.note_media.as_mut() {
                if session.kind == SessionKind::Video {
                    if let Some(frame) = session.pull_frame() {
                        let image = frame.image;
                        match self.note_frame_texture.as_mut() {
                            // 尺寸没变只传子区域（glTexSubImage2D），别每帧重新分配整块纹理。
                            Some(texture) if texture.resolution() == image.resolution() => {
                                texture.set_partial([0, 0], image, egui::TextureOptions::LINEAR);
                            }
                            _ => {
                                self.note_frame_texture = Some(ui.ctx().load_texture(
                                    "video-note-frame",
                                    image,
                                    egui::TextureOptions::LINEAR,
                                ));
                            }
                        }
                        session.mark_frame_presented();
                        pulled_new = true;
                    }
                }
            }
        }
        // 暂停态拖动的「预览帧」播完就停回暂停。
        if self.note_seek_preview > 0 {
            if pulled_new {
                self.note_seek_preview -= 1;
                if self.note_seek_preview == 0 {
                    if let Some(session) = self.note_media.as_mut() {
                        let _ = session.pause();
                    }
                }
            }
        }
        let link = self.note_media.as_ref().map(|session| video_note::Link {
            message_id: session.message_id.max(0) as u64,
            playing: session.is_playing(),
            position_ms: session.position_ms(),
            duration_ms: session.duration_ms(),
            frame: self.note_frame_texture.clone(),
        });
        video_note::set(ui.ctx(), link);
        pulled_new
    }

    /// 视频查看器此刻是否真的在展示视频会话（图片查看器 / 音频 / 查看器已关闭都是 false）。
    /// Android 状态栏联动与退出恢复屏幕方向都以它为准（`App::ui` 每帧开头调用一次）。
    pub(crate) fn video_viewer_open(&self) -> bool {
        self.media_viewer_open
            && self
                .media
                .as_ref()
                .is_some_and(|session| session.kind == SessionKind::Video)
    }

    pub(crate) fn tick_media(&mut self, ui: &mut Ui) -> bool {
        let mut busy = false;
        // 圆视频在消息里就地播放，和查看器互不干扰：各自取帧、各自上屏。
        if self.tick_note_media(ui) {
            busy = true;
            VIDEO_TICK_STATE.store(2, Ordering::Relaxed);
        }
        for event in crate::ui::pages::message::media::take_events(ui.ctx()) {
            match event {
                crate::ui::pages::message::media::MediaUiEvent::Open { message_id } => {
                    if std::env::var_os("TD_TRACE").is_some() {
                        eprintln!("[media] open event id={message_id}");
                    }
                    self.open_media_message(message_id);
                    if std::env::var_os("TD_TRACE").is_some() {
                        eprintln!(
                            "[media] after open viewer_open={} session={} frame={}",
                            self.media_viewer_open,
                            self.media.is_some(),
                            self.media_frame_texture.is_some()
                        );
                    }
                }
                crate::ui::pages::message::media::MediaUiEvent::OpenStory {
                    message_id,
                    poster_chat_id,
                    story_id,
                } => {
                    self.open_story_from_message(message_id, poster_chat_id, story_id);
                }
                crate::ui::pages::message::media::MediaUiEvent::OpenRichPhoto {
                    message_id,
                    file_id,
                } => {
                    self.open_rich_photo(message_id, file_id);
                }
                crate::ui::pages::message::media::MediaUiEvent::OpenRichVideo {
                    message_id,
                    file_id,
                } => {
                    self.open_rich_video(message_id, file_id);
                }
                crate::ui::pages::message::media::MediaUiEvent::OpenRichAudio {
                    message_id,
                    file_id,
                } => {
                    self.open_rich_audio(message_id, file_id);
                }
            }
        }
        if self.image_viewer_open {
            VIDEO_TICK_STATE.store(0, Ordering::Relaxed);
            return self.tick_image_viewer(ui);
        }
        // 本帧视频取帧结果先归零：没有视频会话 / 没拉到帧都不该把主循环拉到 16ms。
        VIDEO_TICK_STATE.store(0, Ordering::Relaxed);
        let mut audio_finished = false;
        if let Some(session) = self.media.as_mut() {
            for event in session.poll() {
                match event {
                    crate::tdlib::media::types::PlayerEvent::Error(message) => {
                        crate::ui::components::toast::error(message);
                        // 音频出错后回到未播放态，避免保留一个永远按了没反应的暂停会话；
                        // 再次点击会从磁盘 / 流重新建会话，失败仍由 toast 明示。
                        if session.kind == SessionKind::Audio {
                            audio_finished = true;
                        }
                    }
                    crate::tdlib::media::types::PlayerEvent::Notice(message) => {
                        crate::ui::components::toast::info(message)
                    }
                    crate::tdlib::media::types::PlayerEvent::EndOfStream
                        if session.kind == SessionKind::Audio =>
                    {
                        audio_finished = true;
                    }
                    _ => {}
                }
            }
            let wants_animation = session.wants_animation();
            if session.kind != SessionKind::Video {
                // 纯音频没有帧可拉：进度条 / 缓冲指示就靠这个保持动画。
                busy |= wants_animation;
            }
            if session.kind == SessionKind::Video {
                let hdr_claimed = {
                    if session.hdr_video() {
                        // 桌面 HDR：源帧交独立 wgpu 窗口呈现，不经过 egui / glow 纹理。
                        sync_video_output_size(ui, session);
                        let pull_started = Instant::now();
                        let pulled = session.pull_hdr_frame();
                        media_perf::note_pull(pull_started.elapsed(), pulled.is_some());
                        if let Some(loop_stats) = session.take_loop_stats() {
                            if loop_stats.0 > 0 {
                                media_perf::note_loop_seeks(
                                    loop_stats.0,
                                    loop_stats.1,
                                    loop_stats.2,
                                );
                            }
                        }
                        if let Some(frame) = pulled {
                            if session.video_size.is_none() {
                                session.video_size =
                                    Some((frame.width as i32, frame.height as i32));
                            }
                            crate::tdlib::media::hdr_wgpu::submit_frame(std::sync::Arc::clone(
                                &frame,
                            ));
                            // wgpu 独立窗口不可用（平台未接 / 设备创建或校验失败）时，
                            // 同一帧退回 CPU 参考色调映射 + 原有 glow 纹理路径，避免黑屏。
                            if crate::tdlib::media::hdr_wgpu::failed() {
                                let image = std::sync::Arc::new(
                                    crate::tdlib::media::hdr::map_frame_to_sdr(&frame),
                                );
                                let size = image.resolution();
                                let same_size = self
                                    .media_frame_texture
                                    .as_ref()
                                    .is_some_and(|texture| texture.resolution() == size);
                                if same_size {
                                    if let Some(texture) = self.media_frame_texture.as_mut() {
                                        texture.set_partial(
                                            [0, 0],
                                            image,
                                            egui::TextureOptions::LINEAR,
                                        );
                                    }
                                } else {
                                    self.media_frame_texture = Some(ui.ctx().load_texture(
                                        "hdr-fallback-sdr-frame",
                                        image,
                                        egui::TextureOptions::LINEAR,
                                    ));
                                }
                            }
                            session.mark_frame_presented();
                            busy = true;
                            VIDEO_TICK_STATE.store(2, Ordering::Relaxed);
                        } else if wants_animation {
                            // HDR 帧只能由 UI tick 提交给 wgpu SurfaceView；若本 tick
                            // 恰好早于下一帧发布（约 1ms 相位差）就退回 2 帧档，会形成
                            // 「15ms 空转 → 30ms 才再取帧」的节拍，60fps 源被 UI 自锁到
                            // 约 30fps（真机 1908×3816 HLG 60fps 卡顿的另一半原因）。
                            // 始终按一个显示帧续排，让下一帧一到就能立刻上屏。
                            VIDEO_TICK_STATE.store(2, Ordering::Relaxed);
                        }
                        true
                    } else {
                        false
                    }
                };
                if hdr_claimed {
                    // HDR 帧已交给独立 wgpu 呈现层；SDR 纹理路径保持原样。
                } else if session.surface_serial().is_some() {
                    // Android 直出：帧直接进 Surface，没有 CPU 帧可拉。解码线程每上屏
                    // 一帧就推进序号，这里只需要保持 16ms 档重绘把手里的纹理画出去；
                    // 仍然调一次 pull_frame，让 loading / 卡顿判定看到「画面在更新」。
                    let _ = session.pull_frame();
                    if session.surface_frame_ready() {
                        session.mark_frame_presented();
                    }
                    busy = true;
                    VIDEO_TICK_STATE.store(2, Ordering::Relaxed);
                } else {
                    sync_video_output_size(ui, session);
                    if let Some((width, height)) = session.output_size() {
                        media_perf::note_output_size(width, height);
                    }
                    let pull_started = Instant::now();
                    let pulled = session.pull_frame();
                    media_perf::note_pull(pull_started.elapsed(), pulled.is_some());
                    if let Some(loop_stats) = session.take_loop_stats() {
                        if loop_stats.0 > 0 {
                            media_perf::note_loop_seeks(loop_stats.0, loop_stats.1, loop_stats.2);
                        }
                    }
                    if let Some(frame) = pulled {
                        // 元数据里没有宽高（个别视频）时，用首帧（此时还没设输出尺寸，
                        // 就是源码尺寸）补上，下一帧就能按显示尺寸重协商。
                        if session.video_size.is_none() {
                            let size = frame.image.resolution();
                            session.video_size = Some((size[0] as i32, size[1] as i32));
                        }
                        let image = frame.image;
                        // 尺寸没变就只传子区域（`set_partial` → glTexSubImage2D）。
                        // egui_glow 对 `ImageDelta::full`（pos=None）每次都要 `glTexImage2D` 重新
                        // 分配纹理存储再传整帧（1080p ≈ 8MB），视频每帧一次等于每秒 480MB 的
                        // 分配 + 上传；`set_partial` 走 `glTexSubImage2D`，只覆写已有存储。
                        // 只有首帧 / 重协商导致尺寸变化时才走整帧 `set`。
                        let size = image.resolution();
                        let started = Instant::now();
                        let same_size = self
                            .media_frame_texture
                            .as_ref()
                            .is_some_and(|texture| texture.resolution() == size);
                        if same_size {
                            if let Some(texture) = self.media_frame_texture.as_mut() {
                                texture.set_partial([0, 0], image, egui::TextureOptions::LINEAR);
                            }
                            media_perf::note_texture_partial(started.elapsed());
                        } else {
                            self.media_frame_texture = Some(ui.ctx().load_texture(
                                "gstreamer-video-frame",
                                image,
                                egui::TextureOptions::LINEAR,
                            ));
                            media_perf::note_texture_full(started.elapsed());
                        }
                        media_perf::note_frame_buffer(!frame.buffer_reused);
                        // 纹理已经上传，查看器本帧随后就会画出这一帧：此时才允许起播时钟。
                        session.mark_frame_presented();
                        // 只有真的拿到新帧才把主循环拉到 16ms 档；空转帧交给档位逻辑降频。
                        busy = true;
                        VIDEO_TICK_STATE.store(2, Ordering::Relaxed);
                    } else if wants_animation {
                        // 还在播但本帧没有新帧：交给 33ms 档，别用 16ms 空转整窗重绘。
                        VIDEO_TICK_STATE.store(1, Ordering::Relaxed);
                    }
                }
            }
            // ASS 原样渲染叠加层：渲染线程只在事件变化/动画节拍时产出新图，
            // 这里按序号取更新；image=None 表示当前无 ASS 字幕，把纹理撤掉。
            if let Some(update) = session.take_subtitle_overlay() {
                match update.image {
                    Some(image) => {
                        let size = image.resolution();
                        let same_size = self
                            .media_ass_texture
                            .as_ref()
                            .is_some_and(|texture| texture.resolution() == size);
                        if same_size {
                            if let Some(texture) = self.media_ass_texture.as_mut() {
                                texture.set_partial([0, 0], image, egui::TextureOptions::LINEAR);
                            }
                        } else {
                            self.media_ass_texture = Some(ui.ctx().load_texture(
                                "media-ass-overlay",
                                image,
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                        busy = true;
                        VIDEO_TICK_STATE.store(2, Ordering::Relaxed);
                    }
                    None => {
                        self.media_ass_texture = None;
                    }
                }
            }
        }
        if audio_finished {
            // 播完 / 出错都释放会话：同一帧的快照随之为 None，富文本语音条与普通语音
            // 的播放键 / 波形进度复位，下一次点击重新开始。
            self.media = None;
        }
        let snapshot = if let Some(session) = self.media.as_ref() {
            Some(crate::ui::pages::message::playback::Snapshot {
                message_id: session.message_id as u64,
                source_key: session.source_key,
                playing: session.is_playing(),
                position_ms: session.position_ms(),
                duration_ms: session.duration_ms(),
            })
        } else {
            self.music_player.as_ref().and_then(|player| {
                let track = player.current()?;
                if track.chat_id == 0 || track.chat_id != self.selected_chat.unwrap_or(0) {
                    return None;
                }
                Some(crate::ui::pages::message::playback::Snapshot {
                    message_id: track.message_id.max(0) as u64,
                    source_key: track.message_id.max(0) as u64,
                    playing: player.playing,
                    position_ms: player.position.as_millis().max(0) as i64,
                    duration_ms: player.duration.as_millis().max(0) as i64,
                })
            })
        };
        crate::ui::pages::message::playback::set(ui.ctx(), snapshot);
        if !self.media_viewer_open {
            crate::tdlib::media::hdr_wgpu::hide();
            self.media_frame_texture = None;
            self.media_ass_texture = None;
            return busy;
        }
        let Some(session) = self.media.as_ref() else {
            self.media_viewer_open = false;
            self.media_frame_texture = None;
            self.media_ass_texture = None;
            return busy;
        };
        // 查看器顶部信息卡：主标题 = 文件名，副标题 = 发送时间 · 大小 · 分辨率。
        let rich_video = self
            .media_playlist
            .get(self.media_playlist_index)
            .and_then(|entry| match entry {
                MediaPlaylistEntry::RichVideo(entry) => Some(entry),
                MediaPlaylistEntry::Message(_) => None,
            });
        let info = self.viewer_message(session.message_id);
        let caption = if let Some(entry) = rich_video {
            entry.caption.clone()
        } else {
            info.as_ref()
                .map(|message| match &message.content {
                    MessageContent::Media(media) => media.caption.clone(),
                    _ => String::new(),
                })
                .unwrap_or_default()
        };
        let (size, width, height) = if let Some(entry) = rich_video {
            (entry.file_size, entry.width, entry.height)
        } else {
            info.as_ref()
                .map(|message| match &message.content {
                    MessageContent::Media(media) => {
                        media_info_for_quality(media, self.media_quality)
                    }
                    MessageContent::Voice(item) => (item.file_size, 0, 0),
                    _ => (0, 0, 0),
                })
                .unwrap_or((0, 0, 0))
        };
        let meta = if rich_video.is_some() || info.is_some() {
            let mut parts: Vec<String> = Vec::new();
            if let Some(message) = info.as_ref() {
                if message.date > 0 {
                    parts.push(format!(
                        "{} {}",
                        crate::data::text::day_label(message.date),
                        crate::data::text::clock_text(message.date)
                    ));
                }
            }
            let size = media_size_label(size);
            if !size.is_empty() {
                parts.push(size);
            }
            let (width, height) = if width > 0 && height > 0 {
                (width, height)
            } else {
                session.video_size.unwrap_or((0, 0))
            };
            if width > 0 && height > 0 {
                parts.push(format!("{width}×{height}"));
            }
            parts.join(" · ")
        } else {
            String::new()
        };
        let qualities = if rich_video.is_some() {
            Vec::new()
        } else if self.media_smoke_qualities.is_empty() {
            self.viewer_message(session.message_id)
                .and_then(|message| match &message.content {
                    MessageContent::Media(media) => Some(quality_options(media)),
                    _ => None,
                })
                .unwrap_or_default()
        } else {
            self.media_smoke_qualities.clone()
        };
        let view = crate::ui::overlays::media_viewer::View {
            caption,
            video: session.kind == SessionKind::Video,
            android: cfg!(target_os = "android"),
            playing: session.is_playing(),
            position_ms: session.position_ms(),
            duration_ms: session.duration_ms(),
            buffering: session.buffering,
            error: session.error.clone(),
            video_size: session.video_size,
            volume: session.volume,
            rate: session.rate(),
            frame: self.media_frame_texture.clone(),
            gpu: session.surface_serial().is_some(),
            gpu_frame_ready: session.surface_frame_ready(),
            hdr_wgpu: session.hdr_video() && !crate::tdlib::media::hdr_wgpu::failed(),
            hdr_frame_ready: session.hdr_frame_ready(),
            qualities,
            quality_id: self.media_quality,
            load_percent: session.load_percent(),
            buffered: session.buffered_ranges(),
            loading: session.loading,
            index: self.media_playlist_index,
            total: self.media_playlist.len(),
            loading_style: self.settings.loading_style,
            style: self.settings.appearance_extra.video_player_style,
            audio_tracks: session.audio_track_count(),
            subtitle_tracks: session.subtitle_track_count(),
            audio_labels: session.audio_track_labels(),
            subtitle_labels: session.subtitle_track_labels(),
            subtitle_text: session.subtitle_text(),
            subtitle_image: self.media_ass_texture.clone(),
            subtitle_is_ass: session.current_subtitle_is_ass(),
            audio_index: session.selected_audio_track(),
            subtitle_index: session.selected_subtitle_track(),
            meta,
        };
        let actions = crate::ui::overlays::media_viewer::show(ui, &view, &mut self.media_viewer_ui);
        for action in actions {
            match action {
                crate::ui::overlays::media_viewer::Action::Close => {
                    if self.media_viewer_ui.fullscreen {
                        set_viewer_fullscreen(ui.ctx(), false);
                    }
                    self.stop_media();
                    return busy;
                }
                crate::ui::overlays::media_viewer::Action::Toggle => {
                    if let Some(session) = self.media.as_mut() {
                        if let Err(error) = session.toggle() {
                            crate::ui::components::toast::error(error);
                        }
                    }
                }
                crate::ui::overlays::media_viewer::Action::Seek(ratio) => {
                    if let Some(session) = self.media.as_mut() {
                        // 松手才下发的一次跳转：播放器先停住等目标帧出来，再按原状态续播。
                        if let Err(error) = session.seek_ratio_on_release(ratio) {
                            crate::ui::components::toast::error(error);
                        }
                    }
                }
                crate::ui::overlays::media_viewer::Action::Volume(volume) => {
                    if let Some(session) = self.media.as_mut() {
                        let _ = session.set_volume(volume);
                    }
                }
                crate::ui::overlays::media_viewer::Action::Mute => {
                    if let Some(session) = self.media.as_mut() {
                        let _ = session.set_volume(if session.volume <= 0.001 { 1.0 } else { 0.0 });
                    }
                }
                crate::ui::overlays::media_viewer::Action::Rate(rate) => {
                    if let Some(session) = self.media.as_mut() {
                        if let Err(error) = session.set_rate(rate) {
                            crate::ui::components::toast::error(error);
                        }
                    }
                }
                crate::ui::overlays::media_viewer::Action::Quality(id) => {
                    if std::env::var_os("TD_TRACE").is_some() {
                        eprintln!("[media] action quality id={id}");
                    }
                    self.switch_media_quality(id);
                }
                crate::ui::overlays::media_viewer::Action::Fullscreen(fullscreen) => {
                    self.media_viewer_ui.fullscreen = fullscreen;
                    set_viewer_fullscreen(ui.ctx(), fullscreen);
                }
                crate::ui::overlays::media_viewer::Action::Rotate => {
                    // Android 视频查看器的旋转按钮：Kotlin 侧按当前方向切竖屏 ↔ 横屏；
                    // 查看器退出时由 app_lifecycle 的每帧同步恢复 manifest 的 user 方向。
                    crate::app_lifecycle::toggle_orientation();
                }
                crate::ui::overlays::media_viewer::Action::Next => self.next_media_message(),
                crate::ui::overlays::media_viewer::Action::Previous => {
                    self.previous_media_message()
                }
                crate::ui::overlays::media_viewer::Action::Retry => {
                    if self.media_playlist.is_empty() {
                        if let Some(id) =
                            self.media.as_ref().map(|session| session.message_id as u64)
                        {
                            self.open_media_message_in_scope(id);
                        }
                    } else {
                        let index = self.media_playlist_index;
                        self.open_media_playlist_entry(index);
                    }
                }
                crate::ui::overlays::media_viewer::Action::AudioTrack(index) => {
                    if let Some(session) = self.media.as_mut() {
                        if let Err(error) = session.select_audio_track(index) {
                            crate::ui::components::toast::error(error);
                        }
                    }
                }
                crate::ui::overlays::media_viewer::Action::SubtitleTrack(index) => {
                    if let Some(session) = self.media.as_mut() {
                        if let Err(error) = session.select_subtitle_track(index) {
                            crate::ui::components::toast::error(error);
                        }
                    }
                }
            }
        }
        // 视频浮层打开时不无条件回到 16ms 档：`busy` 只由「本帧真的拉到新帧」或
        // 音频动画驱动（见上面的取帧段落），空转帧交给 egui_ui 的 33ms / 100ms 档。
        busy
    }

    /// 打开图片查看器：同一会话里的图片组成播放列表，索引按点击的消息定位。
    fn open_image_message(&mut self, message_id: u64) {
        self.profile_viewer_chat = None;
        self.stop_media();
        self.open_image_message_in_scope(message_id);
    }

    /// 已清过查看器状态、且作用域已设置好的图片启动入口。
    fn open_image_message_in_scope(&mut self, message_id: u64) {
        // 消息图片和富文本图片共用同一个查看器：进消息图片时清掉富文本播放列表。
        self.rich_image_playlist.clear();
        self.rich_image_index = 0;
        self.image_playlist = self.viewer_scope_ids(|message| {
            matches!(&message.content, MessageContent::Media(media) if media.media == MediaType::Photo)
        });
        if self.image_playlist.is_empty() {
            self.image_playlist.push(message_id as i64);
        }
        self.image_playlist_index = self
            .image_playlist
            .iter()
            .position(|id| *id == message_id as i64)
            .unwrap_or(0);
        self.image_viewer_open = true;
        self.image_viewer_ui.open();
    }

    /// 点开投票卡里的媒体（`messagePoll.media` / `pollOption.media`）。
    ///
    /// 投票媒体不是消息级媒体，没有独立 message id，所以按 file_id 打开：
    /// 图片进图片查看器（复用 `RichPhotoEntry` 的候选尺寸机制），
    /// 视频 / 动图进播放器。播放列表就把该投票自己的媒体全部收进去，
    /// 这样查看器里的「1/2」和左右切换也有意义。
    pub(crate) fn open_poll_media(&mut self, message_id: i64, file_id: i32, playable: bool) {
        self.profile_viewer_chat = None;
        let Some(message) = self.viewer_message(message_id) else {
            return;
        };
        let crate::store::message::MessageContent::Poll(poll) = &message.content else {
            return;
        };
        // 视频 / 动图：交给 GStreamer 播放器（和消息里的视频同一条链路）。
        if playable && file_id > 0 {
            // 从投票媒体项里取**完整视频**的元数据：播放器必须拿到真实字节数
            // （`MediaSession::tdlib` 用 `size == 0` 判「媒体文件信息不完整」，
            // 画幅比例与本地路径也都来自同一项。顶部媒体和选项媒体都可能被点。
            let item = poll
                .media
                .as_ref()
                .filter(|item| item.file_id == file_id)
                .or_else(|| {
                    poll.options.iter().find_map(|option| {
                        option.media.as_ref().filter(|item| item.file_id == file_id)
                    })
                });
            let (width, height, size, local_path) = item
                .map(|item| {
                    (
                        item.width,
                        item.height,
                        item.file_size,
                        item.local_path.clone(),
                    )
                })
                .unwrap_or((0, 0, 0, None));
            // 没有文件大小也没有本地文件：没法建 RangeServer，先发下载请求并明确反馈
            // （V3 禁止静默 return）。下载完成后 `updateFile` 会带上本地路径，再点即可播。
            if size <= 0 && local_path.is_none() {
                self.queue
                    .request_download(file_id, Priority::High, self.clock);
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.appdata.downloading_video_please_wait",
                ));
                return;
            }
            self.start_media(
                SessionKind::Video,
                &message,
                crate::i18n::tr_owned("AttachVideo"),
                file_id,
                size.max(0) as u64,
                local_path.as_deref(),
                true,
            );
            // 播放器自己的输出比例按视频画面宽高走（不是封面缩略图的 320×301）。
            if width > 0 && height > 0 {
                if let Some(session) = self.media.as_mut() {
                    session.video_size = Some((width, height));
                }
            }
            return;
        }
        // 收集这条投票里所有带缩略图的媒体（顶部 + 各选项）。
        let mut entries: Vec<RichPhotoEntry> = Vec::new();
        let mut push = |item: &crate::store::message::PollMediaItem| {
            let Some(photo) = item.photo.as_ref().filter(|photo| photo.file_id > 0) else {
                return;
            };
            entries.push(RichPhotoEntry {
                candidates: vec![photo.clone()],
                caption: String::new(),
            });
        };
        if let Some(media) = poll.media.as_ref() {
            push(media);
        }
        for option in &poll.options {
            if let Some(media) = option.media.as_ref() {
                push(media);
            }
        }
        if entries.is_empty() {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.this_media_can_t_be_opened_right_now",
            ));
            return;
        }
        let index = entries
            .iter()
            .position(|entry| entry.primary_file_id() == file_id)
            .unwrap_or(0);
        self.stop_media();
        self.image_playlist.clear();
        self.image_playlist_index = 0;
        self.rich_image_playlist = entries;
        self.rich_image_index = index;
        self.image_viewer_open = true;
        self.image_viewer_ui.open();
    }

    /// 「更换头像」服务卡片：静态头像进图片查看器，动态头像进视频播放器。
    ///
    /// 文件句柄直接来自服务消息内嵌的 `chatPhoto`，不需要再向 TDLib 要聊天头像。
    pub(crate) fn open_service_photo(&mut self, message_id: i64) {
        self.profile_viewer_chat = None;
        let Some(message) = self.viewer_message(message_id) else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.the_avatar_message_is_no_longer_available",
            ));
            return;
        };
        let MessageContent::Service(service) = &message.content else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.the_avatar_message_is_no_longer_available",
            ));
            return;
        };
        let Some(view) =
            crate::store::service_photo::ServicePhotoView::from_message_content(&service.data)
        else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.avatar_file_is_missing",
            ));
            return;
        };

        if let Some(animation) = view.animation.as_ref() {
            if animation.size == 0 && animation.local_path.is_none() {
                self.queue
                    .request_download(animation.file_id, Priority::High, self.clock);
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.appdata.downloading_avatar_please_wait",
                ));
                return;
            }
            let title = crate::i18n::tr_owned("AccDescrProfilePicture");
            self.start_media(
                SessionKind::Video,
                &message,
                title,
                animation.file_id,
                animation.size,
                animation.local_path.as_deref(),
                true,
            );
            return;
        }

        let candidates = view.viewer_candidates();
        if !candidates
            .iter()
            .any(|photo| photo.file_id > 0 || photo.local_path.is_some())
        {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.avatar_file_is_missing",
            ));
            return;
        }
        self.stop_media();
        self.image_playlist.clear();
        self.image_playlist_index = 0;
        self.rich_image_playlist = vec![RichPhotoEntry {
            candidates,
            caption: String::new(),
        }];
        self.rich_image_index = 0;
        self.image_viewer_open = true;
        self.image_viewer_ui.open();
    }

    /// 点开富文本块里的图片：把该消息里所有图片块（含拼贴 / 幻灯片）拍成播放列表。
    pub(crate) fn open_rich_photo(&mut self, message_id: u64, file_id: i32) {
        self.profile_viewer_chat = None;
        self.stop_media();
        self.open_rich_photo_in_scope(message_id, file_id);
    }

    fn open_rich_photo_in_scope(&mut self, message_id: u64, file_id: i32) {
        let Some(message) = self.viewer_message(message_id as i64) else {
            return;
        };
        let MessageContent::Rich(rich) = &message.content else {
            return;
        };
        let mut entries = Vec::new();
        collect_rich_photos(&rich.blocks, None, &mut entries);
        if entries.is_empty() {
            return;
        }
        let index = entries
            .iter()
            .position(|entry| entry.primary_file_id() == file_id)
            .unwrap_or(0);
        self.image_playlist.clear();
        self.image_playlist_index = 0;
        self.rich_image_playlist = entries;
        self.rich_image_index = index;
        self.image_viewer_open = true;
        self.image_viewer_ui.open();
    }

    /// 点开富文本块里的视频 / 动图：把该消息里的视频块按显示顺序组成播放列表。
    pub(crate) fn open_rich_video(&mut self, message_id: u64, file_id: i32) {
        self.profile_viewer_chat = None;
        self.stop_media();
        let _ = self.open_rich_video_in_scope(message_id, file_id);
    }

    /// 在当前查看器作用域里打开富文本视频；返回是否真的打开了查看器。
    ///
    /// 失败 / 文件大小未知需要先下载时都在这里给出可见反馈（V3 不许静默）。
    fn open_rich_video_in_scope(&mut self, message_id: u64, file_id: i32) -> bool {
        let Some(message) = self.viewer_message(message_id as i64) else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_media_can_t_be_opened_right_now",
            ));
            return false;
        };
        let MessageContent::Rich(rich) = &message.content else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_media_can_t_be_opened_right_now",
            ));
            return false;
        };
        let mut entries = Vec::new();
        collect_rich_videos(message.id, &rich.blocks, None, &mut entries);
        let Some(index) = entries.iter().position(|entry| entry.file_id == file_id) else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_media_can_t_be_opened_right_now",
            ));
            return false;
        };
        let entry = entries[index].clone();
        self.media_playlist = entries
            .into_iter()
            .map(MediaPlaylistEntry::RichVideo)
            .collect();
        self.media_playlist_index = index;
        self.media_quality = 0;
        if !self.start_rich_video_entry(&entry) {
            self.media_playlist.clear();
            self.media_playlist_index = 0;
            return false;
        }
        true
    }

    /// 从富文本视频条目启动现有媒体查看器（保留已有 playlist 与 index）。
    fn start_rich_video_entry(&mut self, entry: &RichVideoEntry) -> bool {
        if !entry.playable() {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_media_can_t_be_opened_right_now",
            ));
            return false;
        }
        let Some(message) = self.viewer_message(entry.message_id) else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_media_can_t_be_opened_right_now",
            ));
            return false;
        };
        let local = Self::local_media_path(entry.file_id, entry.local_path.as_deref());
        if local.is_none() && entry.file_size <= 0 {
            if entry.file_id > 0 {
                self.queue
                    .request_download(entry.file_id, Priority::High, self.clock);
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.appdata.downloading_video_please_wait",
                ));
            } else {
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.appdata.this_media_can_t_be_opened_right_now",
                ));
            }
            return false;
        }
        let title = if entry.file_name.trim().is_empty() {
            crate::i18n::tr_owned(if entry.animation {
                "own.legacy.gif"
            } else {
                "AttachVideo"
            })
        } else {
            entry.file_name.clone()
        };
        self.start_media(
            SessionKind::Video,
            &message,
            title,
            entry.file_id,
            entry.file_size.max(0) as u64,
            local.as_deref(),
            true,
        );
        if !self.media_viewer_open {
            return false;
        }
        if entry.width > 0 && entry.height > 0 {
            if let Some(session) = self.media.as_mut() {
                session.video_size = Some((entry.width, entry.height));
            }
        }
        true
    }

    /// 地图缩略图：发 `getMapThumbnailFile`。
    ///
    /// 位置消息：`zoom 16`、宽高已按 DPI 放大并 clamp(16,1024)、`scale 1`、带真实 `chat_id`；
    /// 富文本块：zoom 夹 `13..20`、宽高 clamp(16,1024)、`scale 1..3`、`chat_id 0`。
    ///
    /// 两者在这里统一：`request` 里的宽高已经是最终像素尺寸（`map_view::request_pixels`
    /// 按最长边算且保持宽高比），`chat_id` 由绘制时的当前会话写入（未知为 0）。
    pub(crate) fn request_map_thumbnail(
        &mut self,
        request: crate::ui::pages::message::map_view::MapRequest,
    ) {
        self.send(
            crate::tdlib::api::td_api::get_map_thumbnail_file(
                crate::tdlib::api::td_api::Location::location {
                    latitude: request.latitude,
                    longitude: request.longitude,
                    horizontal_accuracy: 0.0,
                },
                request.zoom.clamp(13, 20),
                request.width.clamp(16, 1024),
                request.height.clamp(16, 1024),
                request.scale.clamp(1, 3),
                request.chat_id,
            )
            .with_extra(&format!("map_thumb:{}", request.key)),
        );
    }

    /// `getMapThumbnailFile` 的响应：记下 key → file_id，下一个媒体帧直接画真图。
    pub(crate) fn on_map_thumbnail(&mut self, key: &str, file: &Value) {
        let Some(file_id) = file.get("id").and_then(crate::store::models::int_of) else {
            return;
        };
        if file_id <= 0 || file_id > i32::MAX as i64 {
            return;
        }
        let file_id = file_id as i32;
        crate::ui::pages::message::map_view::note(key, file_id);
        if let Some(path) = crate::store::models::local_path_from_file(file) {
            crate::ui::components::avatars::note_file(file_id, &path);
        }
        // 缩略图下载完成 → 下一帧直接换真图（media_cache 的贴图缓存已由 note_file 更新）。
    }

    /// `getMapThumbnailFile` 失败：允许退避后重试（会永久吞掉，这里不吞）。
    pub(crate) fn on_map_thumbnail_error(&mut self, key: &str) {
        crate::ui::pages::message::map_view::note_error(key);
    }

    /// 富文本图片查看器：与消息图片查看器同一套 UI，只是图源来自块列表。
    fn tick_rich_image_viewer(&mut self, ui: &mut Ui) -> bool {
        let total = self.rich_image_playlist.len();
        let Some(entry) = self.rich_image_playlist.get(self.rich_image_index).cloned() else {
            self.rich_image_playlist.clear();
            self.image_viewer_open = false;
            self.profile_viewer_chat = None;
            return false;
        };
        let load_entry = |entry: &RichPhotoEntry, priority| {
            let candidates: Vec<&crate::store::models::AvatarPhoto> =
                entry.candidates.iter().collect();
            crate::ui::pages::message::media_cache::viewer_texture_best(
                ui.ctx(),
                &candidates,
                entry.primary_file_id(),
                priority,
            )
        };
        let current_image = load_entry(&entry, crate::tdlib::queue::Priority::High);
        let previous_entry = (total > 1)
            .then(|| self.rich_image_playlist[(self.rich_image_index + total - 1) % total].clone());
        let next_entry = (total > 1)
            .then(|| self.rich_image_playlist[(self.rich_image_index + 1) % total].clone());
        let previous_image = previous_entry
            .as_ref()
            .map(|entry| load_entry(entry, crate::tdlib::queue::Priority::Low));
        let next_image = next_entry
            .as_ref()
            .map(|entry| load_entry(entry, crate::tdlib::queue::Priority::Low));
        let state = current_image.state;
        if state == crate::ui::pages::message::media_cache::LoadState::Pending {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(80));
        }
        let error = (state == crate::ui::pages::message::media_cache::LoadState::Failed)
            .then_some("own.common.failed_to_load_image");
        let title = crate::i18n::tr_owned("AttachPhoto");
        let view = crate::ui::overlays::media_viewer::ImageView {
            title: &title,
            message_id: 0,
            caption: &entry.caption,
            texture: current_image.texture.as_ref(),
            previous_texture: previous_image
                .as_ref()
                .and_then(|image| image.texture.as_ref()),
            next_texture: next_image.as_ref().and_then(|image| image.texture.as_ref()),
            album: None,
            error,
            index: self.rich_image_index,
            total,
            loading_style: self.settings.loading_style,
        };
        let actions =
            crate::ui::overlays::media_viewer::show_image(ui, &view, &mut self.image_viewer_ui);
        for action in actions {
            match action {
                crate::ui::overlays::media_viewer::ImageAction::Close => {
                    if self.image_viewer_ui.fullscreen {
                        set_viewer_fullscreen(ui.ctx(), false);
                    }
                    self.image_viewer_open = false;
                    self.profile_viewer_chat = None;
                    self.rich_image_playlist.clear();
                    self.rich_image_index = 0;
                }
                crate::ui::overlays::media_viewer::ImageAction::Previous => {
                    let total = self.rich_image_playlist.len();
                    if total > 0 {
                        self.rich_image_index = (self.rich_image_index + total - 1) % total;
                    }
                }
                crate::ui::overlays::media_viewer::ImageAction::Next => {
                    let total = self.rich_image_playlist.len();
                    if total > 0 {
                        self.rich_image_index = (self.rich_image_index + 1) % total;
                    }
                }
                crate::ui::overlays::media_viewer::ImageAction::SelectAlbumItem { .. } => {}
                crate::ui::overlays::media_viewer::ImageAction::Retry => {
                    if let Some(photo) = entry
                        .candidates
                        .iter()
                        .find(|photo| photo.file_id > 0)
                        .cloned()
                    {
                        crate::ui::pages::message::media_cache::invalidate(
                            photo.file_id,
                            photo.local_path.as_deref(),
                        );
                        crate::ui::components::avatars::request_download(
                            photo.file_id,
                            crate::tdlib::queue::Priority::High,
                        );
                    }
                }
                crate::ui::overlays::media_viewer::ImageAction::Fullscreen(fullscreen) => {
                    self.image_viewer_ui.fullscreen = fullscreen;
                    set_viewer_fullscreen(ui.ctx(), fullscreen);
                }
            }
        }
        self.image_viewer_ui.is_animating()
    }

    /// 图片查看器每帧逻辑：大图解码走 media_cache 查看器高清档（按原图上传），未下载时排 TDLib 下载。
    fn tick_image_viewer(&mut self, ui: &mut Ui) -> bool {
        crate::ui::pages::message::playback::set(ui.ctx(), None);
        if let Some(path) = self.image_smoke.clone() {
            return self.tick_image_smoke(ui, &path);
        }
        if !self.rich_image_playlist.is_empty() {
            return self.tick_rich_image_viewer(ui);
        }
        let Some(message_id) = self.image_playlist.get(self.image_playlist_index).copied() else {
            self.image_viewer_open = false;
            self.profile_viewer_chat = None;
            return false;
        };
        let Some(message) = self.viewer_message(message_id) else {
            self.image_viewer_open = false;
            self.profile_viewer_chat = None;
            return false;
        };
        let MessageContent::Media(media) = &message.content else {
            self.image_viewer_open = false;
            self.profile_viewer_chat = None;
            return false;
        };
        let load_message = |message: &MessageView, priority| -> Option<_> {
            let MessageContent::Media(media) = &message.content else {
                return None;
            };
            // 测试素材 / 旧消息可能只留下 local_path 而没有 photo 候选档；这时直接走本地解码，
            // 否则查看器会永远停在 loading。
            if media.photo_full.is_none() && media.photo.is_none() {
                if let Some(path) = media.local_path.as_deref() {
                    let (texture, state) =
                        crate::ui::pages::message::media_cache::viewer_texture_local(
                            ui.ctx(),
                            path,
                        );
                    return Some(crate::ui::pages::message::media_cache::ViewerImage {
                        preferred_ready: texture.is_some(),
                        texture,
                        state,
                    });
                }
            }
            let candidates: Vec<&crate::store::models::AvatarPhoto> =
                media.photo_full.iter().chain(media.photo.iter()).collect();
            Some(crate::ui::pages::message::media_cache::viewer_texture_best(
                ui.ctx(),
                &candidates,
                media.file_id,
                priority,
            ))
        };
        let total = self.image_playlist.len();
        let Some(current_image) = load_message(&message, crate::tdlib::queue::Priority::High)
        else {
            self.image_viewer_open = false;
            self.profile_viewer_chat = None;
            return false;
        };
        let previous_message = (total > 1)
            .then(|| {
                self.viewer_message(
                    self.image_playlist[(self.image_playlist_index + total - 1) % total],
                )
            })
            .flatten();
        let next_message = (total > 1)
            .then(|| {
                self.viewer_message(self.image_playlist[(self.image_playlist_index + 1) % total])
            })
            .flatten();
        let previous_image = previous_message
            .and_then(|message| load_message(&message, crate::tdlib::queue::Priority::Low));
        let next_image = next_message
            .and_then(|message| load_message(&message, crate::tdlib::queue::Priority::Low));
        let state = current_image.state;
        if state == crate::ui::pages::message::media_cache::LoadState::Pending {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(80));
        }
        let error = (state == crate::ui::pages::message::media_cache::LoadState::Failed)
            .then_some("own.common.failed_to_load_image");
        let title = if media.file_name.trim().is_empty() {
            "AttachPhoto"
        } else {
            media.file_name.as_str()
        };
        let album_owned = self.album_snapshot_for_message(&message);
        let album = album_owned.as_ref().and_then(|snapshot| {
            let items: Vec<ImageAlbumItem<'_>> = snapshot
                .items
                .iter()
                .map(|item| ImageAlbumItem {
                    message_id: item.message_id,
                    playlist_index: item.playlist_index,
                    photo: item.photo.as_ref(),
                    gradient: item.gradient,
                    kind: item.kind,
                    aspect_ratio: item.aspect_ratio,
                })
                .collect();
            let current = items
                .iter()
                .position(|item| item.message_id == message.id)?;
            (items.len() > 1).then(|| ImageAlbum {
                group_id: snapshot.group_id,
                items,
                current,
            })
        });
        let view = crate::ui::overlays::media_viewer::ImageView {
            title,
            message_id: message.id,
            caption: &media.caption,
            texture: current_image.texture.as_ref(),
            previous_texture: previous_image
                .as_ref()
                .and_then(|image| image.texture.as_ref()),
            next_texture: next_image.as_ref().and_then(|image| image.texture.as_ref()),
            album,
            error,
            index: self.image_playlist_index,
            total,
            loading_style: self.settings.loading_style,
        };
        let actions =
            crate::ui::overlays::media_viewer::show_image(ui, &view, &mut self.image_viewer_ui);
        for action in actions {
            match action {
                crate::ui::overlays::media_viewer::ImageAction::Close => {
                    if self.image_viewer_ui.fullscreen {
                        set_viewer_fullscreen(ui.ctx(), false);
                    }
                    self.image_viewer_open = false;
                    self.profile_viewer_chat = None;
                }
                crate::ui::overlays::media_viewer::ImageAction::Previous => {
                    if !self.image_playlist.is_empty() {
                        self.image_playlist_index =
                            (self.image_playlist_index + self.image_playlist.len() - 1)
                                % self.image_playlist.len();
                    }
                }
                crate::ui::overlays::media_viewer::ImageAction::Next => {
                    if !self.image_playlist.is_empty() {
                        self.image_playlist_index =
                            (self.image_playlist_index + 1) % self.image_playlist.len();
                    }
                }
                crate::ui::overlays::media_viewer::ImageAction::SelectAlbumItem {
                    message_id,
                    playlist_index,
                } => {
                    if let Some(target_index) = playlist_index
                        .filter(|index| *index < self.image_playlist.len())
                        .or_else(|| self.image_playlist.iter().position(|id| *id == message_id))
                    {
                        self.image_playlist_index = target_index;
                    } else if self.profile_viewer_chat.is_some() {
                        self.image_viewer_open = false;
                        self.image_viewer_ui = Default::default();
                        self.open_profile_album_item(message_id);
                    } else {
                        self.image_viewer_open = false;
                        self.image_viewer_ui = Default::default();
                        self.profile_viewer_chat = None;
                        self.open_media_message_in_scope(message_id as u64);
                    }
                }
                crate::ui::overlays::media_viewer::ImageAction::Retry => {
                    let retry_photo = media.photo_full.as_ref().or(media.photo.as_ref());
                    let file_id = retry_photo
                        .map(|photo| photo.file_id)
                        .filter(|id| *id > 0)
                        .unwrap_or(media.file_id);
                    let local_path = retry_photo.and_then(|photo| photo.local_path.as_deref());
                    crate::ui::pages::message::media_cache::invalidate(file_id, local_path);
                    if file_id > 0 {
                        crate::ui::components::avatars::request_download(
                            file_id,
                            crate::tdlib::queue::Priority::High,
                        );
                    }
                }
                crate::ui::overlays::media_viewer::ImageAction::Fullscreen(fullscreen) => {
                    self.image_viewer_ui.fullscreen = fullscreen;
                    set_viewer_fullscreen(ui.ctx(), fullscreen);
                }
            }
        }
        self.image_viewer_ui.is_animating()
    }

    /// 本地图片查看器：`TD_PHOTO_SMOKE` 调试钩子（截图用）与 `open_local_image`
    /// （投票媒体预览）共用，不经过消息模型，直接按本地文件解码上屏。
    fn tick_image_smoke(&mut self, ui: &mut Ui, path: &std::path::Path) -> bool {
        let (texture, state) =
            crate::ui::pages::message::media_cache::viewer_texture_local(ui.ctx(), path);
        if state == crate::ui::pages::message::media_cache::LoadState::Pending {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(80));
        }
        let error = (state == crate::ui::pages::message::media_cache::LoadState::Failed)
            .then_some("own.common.failed_to_load_image");
        let title = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("AttachPhoto");
        let view = crate::ui::overlays::media_viewer::ImageView {
            title,
            message_id: 0,
            caption: &self.image_smoke_caption,
            texture: texture.as_ref(),
            previous_texture: None,
            next_texture: None,
            album: None,
            error,
            index: 0,
            total: 1,
            loading_style: self.settings.loading_style,
        };
        let actions =
            crate::ui::overlays::media_viewer::show_image(ui, &view, &mut self.image_viewer_ui);
        for action in actions {
            match action {
                crate::ui::overlays::media_viewer::ImageAction::Close => {
                    if self.image_viewer_ui.fullscreen {
                        set_viewer_fullscreen(ui.ctx(), false);
                    }
                    self.stop_media();
                }
                crate::ui::overlays::media_viewer::ImageAction::Retry => {
                    crate::ui::pages::message::media_cache::invalidate(0, Some(path));
                }
                crate::ui::overlays::media_viewer::ImageAction::Fullscreen(fullscreen) => {
                    self.image_viewer_ui.fullscreen = fullscreen;
                    set_viewer_fullscreen(ui.ctx(), fullscreen);
                }
                _ => {}
            }
        }
        self.image_viewer_ui.is_animating()
    }

    /// 切换视频画质：保持播放位置/播放态/音量，整条 GStreamer 会话换源重建。
    fn switch_media_quality(&mut self, quality_id: i64) {
        let Some(session) = self.media.as_ref() else {
            return;
        };
        if self.media_quality == quality_id {
            return;
        }
        if std::env::var_os("TD_TRACE").is_some() {
            eprintln!("[media] switch quality id={quality_id}");
        }
        let message_id = session.message_id;
        let position_ms = session.position_ms();
        let was_playing = session.is_playing();
        let volume = session.volume;
        let rate = session.rate();
        let looping = session.looping;
        let kind = session.kind;
        let title = session.title.clone();
        let current_size = session.video_size;
        let Some(message) = self.viewer_message(message_id) else {
            return;
        };
        let MessageContent::Media(media) = &message.content else {
            return;
        };
        let (file_id, size, video_size) = if quality_id == 0 {
            let main_size = (media.width > 0 && media.height > 0)
                .then_some((media.width, media.height))
                .or(current_size);
            (media.file_id, media.file_size.max(0) as u64, main_size)
        } else {
            let Some(alternative) = media
                .alternative_videos
                .iter()
                .find(|alternative| alternative.file_id as i64 == quality_id)
            else {
                return;
            };
            (
                alternative.file_id,
                alternative.file_size.max(0) as u64,
                Some((alternative.width, alternative.height)),
            )
        };
        let runtime = crate::paths::media_runtime_dir();
        // 先丢掉旧会话再建新会话：避免两条 playbin 同时占着音频设备/时钟。
        self.media = None;
        self.media_frame_texture = None;
        self.media_ass_texture = None;
        #[cfg(target_os = "android")]
        {
            crate::tdlib::media::android_surface::clear_current_frame();
            // 切画质后新会话仍应是直出；否则会退回 CPU 帧路径。
            if kind == SessionKind::Video {
                crate::tdlib::media::android_surface::request_next_session_surface();
            }
        }
        let local = Self::quality_local_media_path_with(
            quality_id,
            file_id,
            media.local_path.as_deref(),
            crate::store::media_files::get,
        );
        let result = match local.as_deref() {
            Some(path) => MediaSession::local(kind, message_id, title, path, &runtime),
            None => MediaSession::tdlib(kind, message_id, title, file_id, size, &runtime),
        };
        match result {
            Ok(mut new_session) => {
                new_session.video_size = video_size;
                new_session.set_loop(looping);
                let _ = new_session.set_volume(volume);
                if !was_playing {
                    let _ = new_session.pause();
                }
                let _ = new_session.set_rate(rate);
                if position_ms > 0 {
                    let _ = new_session.seek_ms(position_ms);
                }
                self.media = Some(new_session);
                self.media_quality = quality_id;
            }
            Err(error) => crate::ui::components::toast::error(error),
        }
    }
}

/// 视频画质列表：主文件（原画）+ alternative 档位；没有 alternative 时返回空，
/// 查看器只显示分辨率标签、不弹菜单。
fn quality_options(media: &MediaContent) -> Vec<crate::ui::overlays::media_viewer::Quality> {
    if media.media != MediaType::Video || media.alternative_videos.is_empty() {
        return Vec::new();
    }
    let mut qualities = Vec::with_capacity(media.alternative_videos.len() + 1);
    qualities.push(crate::ui::overlays::media_viewer::Quality {
        id: 0,
        label: "QualityOriginal".to_owned(),
        codec: String::new(),
        size: media.file_size.max(0) as u64,
    });
    for alternative in &media.alternative_videos {
        qualities.push(crate::ui::overlays::media_viewer::Quality {
            id: alternative.file_id as i64,
            label: quality_label(alternative.height),
            codec: codec_label(&alternative.codec),
            size: alternative.file_size.max(0) as u64,
        });
    }
    qualities
}

/// 顶部信息卡跟随当前画质；备用视频没有播放时仍显示原画元数据会误导用户。
fn media_info_for_quality(media: &MediaContent, quality_id: i64) -> (i64, i32, i32) {
    if quality_id != 0 {
        if let Some(alternative) = media
            .alternative_videos
            .iter()
            .find(|alternative| alternative.file_id as i64 == quality_id)
        {
            return (alternative.file_size, alternative.width, alternative.height);
        }
    }
    (media.file_size, media.width, media.height)
}

fn quality_label(height: i32) -> String {
    match height {
        2160.. => "4K".to_owned(),
        1440.. => "1440p".to_owned(),
        1080.. => "1080p".to_owned(),
        720.. => "720p".to_owned(),
        480.. => "480p".to_owned(),
        360.. => "360p".to_owned(),
        240.. => "240p".to_owned(),
        144.. => "144p".to_owned(),
        _ => "SD".to_owned(),
    }
}

fn codec_label(codec: &str) -> String {
    let codec = codec.trim().to_ascii_lowercase();
    if codec.contains("av1") || codec.contains("av01") {
        "AV1".to_owned()
    } else if codec.contains("h265") || codec.contains("h.265") || codec.contains("hevc") {
        "H.265".to_owned()
    } else if codec.contains("vp9") {
        "VP9".to_owned()
    } else if codec.contains("vp8") {
        "VP8".to_owned()
    } else if codec.contains("h264") || codec.contains("h.264") || codec.contains("avc") {
        "H.264".to_owned()
    } else if codec.contains("mpeg4") || codec.contains("mp4v") {
        "MPEG-4".to_owned()
    } else {
        codec.to_ascii_uppercase()
    }
}

/// 把一条富消息里的图片块按显示顺序拍平成查看器播放列表。
///
/// 拼贴 / 幻灯片 / 封面 / 折叠块里的图片都算「同一组」，点其中任意一张就能左右翻；
/// `group_caption` 是所在组（拼贴 / 幻灯片）的说明文字：组内每张都用它，保证查看器
/// 与气泡里画的那一条一致；`None` = 不在组里（单张图用自己的 caption）。
fn collect_rich_photos(
    blocks: &[crate::store::rich::RichBlock],
    group_caption: Option<&str>,
    out: &mut Vec<RichPhotoEntry>,
) {
    use crate::store::rich::RichBlock;
    for block in blocks {
        match block {
            RichBlock::Photo(photo) => push_rich_photo(photo, group_caption, out),
            RichBlock::Collage { blocks, caption } | RichBlock::Slideshow { blocks, caption } => {
                // 拼贴 / 幻灯片是「一组」：说明属于整组，组内每张都显示同一条
                // （气泡里也只画这一条，见 `effective_caption`）。
                let caption = album_caption(blocks, caption, group_caption.unwrap_or_default());
                collect_rich_photos(blocks, Some(&caption), out);
            }
            RichBlock::Cover(inner) => {
                collect_rich_photos(std::slice::from_ref(inner.as_ref()), group_caption, out)
            }
            RichBlock::Details { blocks, .. } | RichBlock::BlockQuote { blocks, .. } => {
                collect_rich_photos(blocks, group_caption, out)
            }
            RichBlock::List(list) => {
                for item in &list.items {
                    collect_rich_photos(&item.blocks, group_caption, out);
                }
            }
            // 图片也可能被机器人塞进 `pageBlockDocument`（收藏样例的 `.jpg` 就是），
            // 点开必须进同一个应用内查看器。拼贴 / 幻灯片只把 Photo / Video 当格子画，
            // 文档不是可见格子，所以只在组外收，避免列表里多出看不见的条目。
            RichBlock::Document(document)
                if group_caption.is_none()
                    && document.media_kind()
                        == crate::store::rich::RichDocumentMediaKind::Image =>
            {
                push_rich_document_photo(document, out)
            }
            _ => {}
        }
    }
}

/// 拼贴 / 幻灯片的说明文字：容器自己的 caption 为空时取首个子块的 caption。
///
/// TDLib 存下来的富消息经常把整组说明挂在首图上（`pageBlockCollage.caption` 为空），
/// 渲染侧 `effective_caption` 也是这个顺序。查看器属于「同一组内的任意一张」，
/// 说明必须跟着整组走——否则翻到第二张起说明就消失、或者同一组里两张显示不同文案
/// （反馈的「描述信息显示问题」）。
fn album_caption(
    blocks: &[crate::store::rich::RichBlock],
    caption: &crate::store::rich::RichCaption,
    inherited: &str,
) -> String {
    use crate::store::rich::{RichBlock, RichCaption};
    fn first_child_caption(blocks: &[RichBlock]) -> Option<&RichCaption> {
        for block in blocks {
            match block {
                RichBlock::Photo(photo) if !photo.caption.text.is_empty() => {
                    return Some(&photo.caption);
                }
                RichBlock::Video(video) | RichBlock::Animation(video)
                    if !video.caption.text.is_empty() =>
                {
                    return Some(&video.caption);
                }
                _ => {}
            }
        }
        None
    }
    if !caption.text.is_empty() {
        return caption.text.plain();
    }
    first_child_caption(blocks)
        .map(|caption| caption.text.plain())
        .unwrap_or_else(|| inherited.to_owned())
}

fn push_rich_photo(
    photo: &crate::store::rich::RichPhoto,
    group_caption: Option<&str>,
    out: &mut Vec<RichPhotoEntry>,
) {
    let mut candidates = Vec::new();
    if let Some(full) = photo.full.clone() {
        if full.file_id > 0 || full.local_path.is_some() {
            candidates.push(full);
        }
    }
    if let Some(thumb) = photo.thumb.clone() {
        candidates.push(thumb);
    }
    if candidates.is_empty() {
        return;
    }
    // 组内照片用整组说明（与气泡一致）；不在组里的单张用自己的 caption。
    let caption = group_caption
        .filter(|caption| !caption.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| (!photo.caption.text.is_empty()).then(|| photo.caption.text.plain()))
        .unwrap_or_default();
    out.push(RichPhotoEntry {
        candidates,
        caption,
    });
}

/// 图片文件块 → 查看器的一项：整份文件当大图档（file_id 就是 `document.document.id`），
/// 文档自带的缩略图只做兜底档（大图没下好时先给预览）。
fn push_rich_document_photo(
    document: &crate::store::rich::RichDocument,
    out: &mut Vec<RichPhotoEntry>,
) {
    if document.file_id <= 0 && document.local_path.is_none() {
        return;
    }
    let mut candidates = vec![crate::store::models::AvatarPhoto {
        id: i64::from(document.file_id.max(0)),
        mini: None,
        file_id: document.file_id.max(0),
        local_path: document.local_path.clone(),
        has_animation: false,
        animation: None,
    }];
    if let Some(thumb) = document.thumb.clone() {
        if thumb.file_id != document.file_id {
            candidates.push(thumb);
        }
    }
    out.push(RichPhotoEntry {
        candidates,
        caption: document.caption.text.plain(),
    });
}

/// 把一条富消息里的视频 / 动图块按显示顺序拍平成查看器播放列表。
///
/// 只收带可播放文件句柄或本地路径的块；拼贴 / 幻灯片里的视频同样算一组，
/// 组内沿用整组说明，保证切换条目时说明与气泡一致。
fn collect_rich_videos(
    message_id: i64,
    blocks: &[crate::store::rich::RichBlock],
    group_caption: Option<&str>,
    out: &mut Vec<RichVideoEntry>,
) {
    use crate::store::rich::RichBlock;
    for block in blocks {
        match block {
            RichBlock::Video(video) | RichBlock::Animation(video) => {
                push_rich_video(message_id, video, group_caption, out)
            }
            RichBlock::Collage { blocks, caption } | RichBlock::Slideshow { blocks, caption } => {
                let caption = album_caption(blocks, caption, group_caption.unwrap_or_default());
                collect_rich_videos(message_id, blocks, Some(&caption), out);
            }
            RichBlock::Cover(inner) => collect_rich_videos(
                message_id,
                std::slice::from_ref(inner.as_ref()),
                group_caption,
                out,
            ),
            RichBlock::Details { blocks, .. }
            | RichBlock::BlockQuote { blocks, .. }
            | RichBlock::EmbeddedPost { blocks, .. } => {
                collect_rich_videos(message_id, blocks, group_caption, out)
            }
            RichBlock::List(list) => {
                for item in &list.items {
                    collect_rich_videos(message_id, &item.blocks, group_caption, out);
                }
            }
            // 机器人常把视频 / 动图塞进 `pageBlockDocument`（收藏样例的 `.mp4` 就是这样）：
            // 它们在气泡里是文件卡，点开却必须进同一个查看器，播放列表也得包含它们。
            // 拼贴 / 幻灯片只把 Photo / Video 当格子画（`TileRef::from_block`），文档不是
            // 可见格子，所以只在组外（`group_caption` 为空）收，避免列表里多出看不见的条目。
            RichBlock::Document(document)
                if group_caption.is_none()
                    && matches!(
                        document.media_kind(),
                        crate::store::rich::RichDocumentMediaKind::Video
                            | crate::store::rich::RichDocumentMediaKind::Animation
                    ) =>
            {
                push_rich_document_video(message_id, document, out)
            }
            _ => {}
        }
    }
}

fn push_rich_video(
    message_id: i64,
    video: &crate::store::rich::RichVideo,
    group_caption: Option<&str>,
    out: &mut Vec<RichVideoEntry>,
) {
    if video.file_id <= 0 && video.local_path.is_none() {
        return;
    }
    let caption = group_caption
        .filter(|caption| !caption.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| (!video.caption.text.is_empty()).then(|| video.caption.text.plain()))
        .unwrap_or_default();
    out.push(RichVideoEntry {
        message_id,
        file_id: video.file_id,
        file_size: video.file_size.max(0),
        local_path: video.local_path.clone(),
        file_name: video.file_name.clone(),
        width: video.width,
        height: video.height,
        animation: video.animation,
        caption,
    });
}

/// 文件块里的视频 / 动图 → 查看器播放列表的一项（字段取自文档本身）。
fn push_rich_document_video(
    message_id: i64,
    document: &crate::store::rich::RichDocument,
    out: &mut Vec<RichVideoEntry>,
) {
    if document.file_id <= 0 && document.local_path.is_none() {
        return;
    }
    out.push(RichVideoEntry {
        message_id,
        file_id: document.file_id,
        file_size: document.file_size.max(0),
        local_path: document.local_path.clone(),
        file_name: document.file_name.clone(),
        // 文件块没有视频宽高；查看器用解码出的首帧尺寸（`start_rich_video_entry` 里补）。
        width: 0,
        height: 0,
        animation: document.media_kind() == crate::store::rich::RichDocumentMediaKind::Animation,
        caption: document.caption.text.plain(),
    });
}
