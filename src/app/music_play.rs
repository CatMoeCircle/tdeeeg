//! 音乐播放器与资料页音乐的 App 接线（rodio + TDLib 文件下载）。
//!
//! 播放器本体在 ui::pages::music_player（纯状态机 + RodioBackend + overlay）；本文件是 App 侧胶水：
//! - 首次播放时在后台线程创建音频输出（`MusicPlayerState::try_default`，失败 toast 不 panic），
//!   UI 线程只收结果并执行排队中的播放请求；
//! - 资料页音乐卡 / 音乐标签行 / 聊天普通音频 → 统一播放列表；
//! 卡片先拉 `getUserProfileAudios` 的整份资料音乐
//!   播放器列表才是这个用户的全部曲目，而不是卡片那一首；
//! - 每帧 tick、下载请求、下载进度、播放事件（toast）；
//! - 复用 note_music_file_ready 接收 updateFile 完成回调。
//!
//! 数据流：MusicRow（store::profile）→ MusicTrack（file_id/message_id/本地缓存路径）→
//! 播放器。没有本地路径时播放器只置 `download=Some`，由本文件每帧向 RequestQueue 请求下载；
//! TDLib 的 `updateFile` 到达后经 `note_music_file_update` 喂进度，下载完成再交回播放器自动开播。

use super::*;
use crate::smtc::MediaCommand;
use crate::store::message::MessageContent;
use crate::ui::pages::music_player::{
    MusicContextAction, MusicPlayerEvent, MusicPlayerState, MusicTrack, RepeatMode,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

///
/// 只接受真实存在的本地文件（示例数据构建没有音频资源，不伪造可播放文件）；
/// 只在主界面触发，避免开屏动画期间开始播放。
const MUSIC_DEMO_ENV: &str = "TD_MUSIC_DEMO";

/// 资料页音乐行 → 播放器曲目。
///
/// 本地已经下载完成的文件直接带路径（`store::media_files` 是 TDLib 完成文件的登记表），
/// 没下载过就留空路径并把 file_id 交给播放器等待下载；两者都没有时 file_id 为 0，
/// 播放器会给出「缺少可播放文件」错误（不静默失败）。
pub(crate) fn music_track_from_row(row: &MusicRow) -> MusicTrack {
    let file_id = row.file_id.filter(|id| *id > 0).unwrap_or(0);
    let mut track = MusicTrack::new(
        file_id,
        row.message_id.unwrap_or(0),
        row.title.clone(),
        row.performer.clone(),
        Duration::from_secs(u64::from(row.duration)),
        row.file_size.max(0),
    );
    if let Some(path) = crate::store::media_files::get(file_id) {
        track = track.with_local_path(path);
    }
    if let Some(cover) = row.cover.clone() {
        track = track.with_cover(cover);
    }
    track
}

/// 一组资料页音乐行 → 播放器播放列表（顺序与页面一致，点击第 index 行播第 index 首）。
pub(crate) fn music_tracks_from_rows(rows: &[MusicRow]) -> Vec<MusicTrack> {
    rows.iter().map(music_track_from_row).collect()
}

/// `getUserProfileAudios` 单次最多 100 首（样传 100）：
/// 资料音乐列表本身有上限，一次拉全，不做分页。
const PROFILE_AUDIO_LIMIT: i32 = 100;

/// 播放器建流期间排队的首个播放动作；设备就绪后按同一个入口执行。
pub(crate) enum MusicStartRequest {
    Play {
        tracks: Vec<MusicTrack>,
        index: usize,
    },
    Inline {
        tracks: Vec<MusicTrack>,
        index: usize,
    },
}

impl MusicStartRequest {
    fn apply(self, player: &mut MusicPlayerState) {
        match self {
            Self::Play { tracks, index } => player.play(tracks, index),
            Self::Inline { tracks, index } => player.play_inline(tracks, index),
        }
    }
}

/// 资料页音乐卡的在飞请求：`getUserProfileAudios` 回来后按 key 对号入座。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProfileAudiosRequest {
    pub key: String,
    pub user_id: i64,
    /// 要起播的曲目 file_id（0 = 列表第一首）。
    pub start_file_id: i32,
}

/// `getUserProfileAudios` 的返回值（`audios` 数组）→ 资料页音乐行。
///
/// 资料音乐不是消息：没有 message_id / chat_id，播放器只按 file_id 请求下载，
/// 右键菜单因此没有「跳转消息」。
pub(crate) fn profile_audio_rows(update: &Value) -> Vec<MusicRow> {
    update
        .get("audios")
        .and_then(Value::as_array)
        .map(|audios| {
            audios
                .iter()
                .filter_map(crate::store::profile::parse_audio_row)
                .collect()
        })
        .unwrap_or_default()
}

/// 资料音乐列表里要起播的下标：优先同 file_id，找不到就从第一首开始。
fn profile_audio_start(tracks: &[MusicTrack], file_id: i32) -> usize {
    tracks
        .iter()
        .position(|track| track.file_id > 0 && track.file_id == file_id)
        .unwrap_or(0)
}

/// 聊天普通音频消息 → 播放器曲目；语音/视频备注不走这里。
pub(crate) fn music_track_from_message(message: &MessageView, chat_id: i64) -> Option<MusicTrack> {
    let MessageContent::File(item) = &message.content else {
        return None;
    };
    if !item.audio {
        return None;
    }
    let title = if item.title.trim().is_empty() {
        item.name.clone()
    } else {
        item.title.clone()
    };
    let file_id = item.file_id.max(0);
    let mut track = MusicTrack::new(
        file_id,
        message.id,
        title,
        item.performer.clone(),
        Duration::from_secs(item.duration.max(0) as u64),
        item.size.max(0),
    )
    .with_chat(chat_id);
    if let Some(path) = item
        .local_path
        .clone()
        .or_else(|| crate::store::media_files::get(file_id))
    {
        track = track.with_local_path(path);
    }
    if let Some(cover) = item.thumb.clone() {
        track = track.with_cover(cover);
    }
    Some(track)
}

/// 聊天音频搜索请求的在飞身份；响应必须精确匹配 key 才能更新播放队列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MusicQueueRequest {
    pub key: String,
    pub account_id: String,
    pub chat_id: i64,
    pub selected_message_id: i64,
}

/// 当前会话音频消息按页面顺序组成队列，并定位点击曲目。
pub(crate) fn chat_music_playlist(
    messages: &[MessageView],
    selected_message_id: i64,
    chat_id: i64,
) -> Option<(Vec<MusicTrack>, usize)> {
    let tracks: Vec<MusicTrack> = messages
        .iter()
        .filter_map(|message| music_track_from_message(message, chat_id))
        .collect();
    let index = tracks
        .iter()
        .position(|track| track.message_id == selected_message_id)?;
    Some((tracks, index))
}

/// 播放器当前曲目是否就是资料页这一行（决定音乐卡是「继续播放/暂停」还是「播新的」）。
fn same_music_row(track: &MusicTrack, row: &MusicRow) -> bool {
    let file_id = row.file_id.filter(|id| *id > 0).unwrap_or(0);
    if file_id > 0 && track.file_id > 0 {
        return file_id == track.file_id;
    }
    // 没有 file_id 的旧数据按标题 + 演唱者判同一首。
    track.title == row.title && track.performer == row.performer
}

/// 资料页音乐卡点击后的动作；拆成纯函数便于单测。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProfileMusicAction {
    /// 当前正在播的就是这一首：点封面控制暂停。
    TogglePause,
    /// 就是这一首但已暂停：打开播放器并从暂停位置继续。
    Resume,
    /// 换一首（含首次播放）：重建单曲播放列表并打开覆盖层。
    Play,
}

fn profile_music_action(
    current: Option<&MusicTrack>,
    row: &MusicRow,
    active: bool,
) -> ProfileMusicAction {
    match current {
        Some(track) if same_music_row(track, row) => {
            if active {
                ProfileMusicAction::TogglePause
            } else {
                ProfileMusicAction::Resume
            }
        }
        _ => ProfileMusicAction::Play,
    }
}

/// `updateFile` / `file` 里与音乐下载有关的最小信息（已从 JSON 归一）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MusicFileUpdate {
    pub file_id: i32,
    /// `local.is_downloading_completed`。
    pub completed: bool,
    /// `local.path`：只有完成时才当播放路径用。
    pub path: Option<PathBuf>,
    pub downloaded: i64,
    /// `expected_size`（未知时退回 `size`）；<= 0 表示总大小未知，不画假百分比。
    pub expected: i64,
}

/// 解析 TDLib `file` 对象。字段缺失 / id 非正数时返回 None（调用方忽略）。
pub(crate) fn music_file_update_from_json(file: &Value) -> Option<MusicFileUpdate> {
    let raw_id = file.get("id").and_then(Value::as_i64)?;
    let file_id = i32::try_from(raw_id).ok().filter(|id| *id > 0)?;
    let path = file
        .pointer("/local/path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let completed = file
        .pointer("/local/is_downloading_completed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let expected = crate::store::models::int_field(file, "expected_size")
        .filter(|size| *size > 0)
        .or_else(|| crate::store::models::int_field(file, "size"))
        .unwrap_or(0);
    let downloaded = file
        .pointer("/local/downloaded_size")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0);
    Some(MusicFileUpdate {
        file_id,
        completed,
        path,
        downloaded,
        expected,
    })
}

impl App {
    pub(crate) fn handle_music_player_event(&mut self, event: MusicPlayerEvent) {
        match event {
            MusicPlayerEvent::PlaybackError(error) => {
                crate::ui::components::toast::error(format!("音乐播放失败：{error}"));
            }
            MusicPlayerEvent::TrackEnded { .. } => {}
            MusicPlayerEvent::ContextAction(action) => self.handle_music_context_action(action),
        }
    }

    fn handle_music_context_action(&mut self, action: MusicContextAction) {
        match action {
            MusicContextAction::JumpToMessage {
                chat_id,
                message_id,
            } => {
                if let Some(player) = self.music_player.as_mut() {
                    player.close_overlay();
                }
                self.close_profile();
                self.route = Route::Chats;
                if self.selected_chat != Some(chat_id) {
                    self.open_chat(chat_id);
                }
                self.jump_to_message(message_id);
            }
            MusicContextAction::RevealFile { path } => {
                if let Err(error) = crate::ui::overlays::downloads::reveal_path(&path) {
                    crate::ui::components::toast::error(error);
                }
            }
            MusicContextAction::SaveAs {
                path,
                suggested_name,
            } => {
                #[cfg(target_os = "android")]
                {
                    // Android 没有 rfd 的保存对话框：直接复制到公共下载目录，复制完成后
                    // 由 `poll_android_save_results` 提示实际路径。
                    if let Err(error) =
                        crate::app_lifecycle::save_to_android_downloads(&path, &suggested_name)
                    {
                        crate::ui::components::toast::error(format!("另存为失败：{error}"));
                    }
                }
                #[cfg(not(target_os = "android"))]
                if let Some(target) = crate::filedlg::FileDialog::new()
                    .set_file_name(&suggested_name)
                    .save_file()
                {
                    if let Err(error) = std::fs::copy(&path, &target) {
                        crate::ui::components::toast::error(format!("另存为失败：{error}"));
                    } else {
                        crate::ui::components::toast::success("已另存为");
                    }
                }
            }
            MusicContextAction::SaveToProfile {
                file_id,
                title,
                performer,
                duration,
            } => {
                let audio = crate::tdlib::api::td_api::InputAudio::inputAudio {
                    audio: crate::tdlib::api::td_api::InputFile::inputFileId { id: file_id },
                    album_cover_thumbnail: None,
                    duration,
                    title,
                    performer,
                };
                let key = format!("profile_audio_add:{file_id}");
                if self.queue.push(
                    key,
                    Priority::Normal,
                    crate::tdlib::api::td_api::add_profile_audio(audio),
                ) {
                    crate::ui::components::toast::info("正在保存到我的资料");
                }
            }
            MusicContextAction::RemoveFromProfile { file_id } => {
                let key = format!("profile_audio_remove:{file_id}");
                if self.queue.push(
                    key,
                    Priority::Normal,
                    crate::tdlib::api::td_api::remove_profile_audio(file_id),
                ) {
                    crate::ui::components::toast::info("正在从我的资料移除");
                }
            }
            MusicContextAction::RemoveFromPlaylist { index } => {
                if let Some(player) = self.music_player.as_mut() {
                    player.remove_from_playlist(index);
                }
            }
        }
    }

    /// Android：取走 Kotlin 后台另存为的结果并提示（成功提示实际保存到的完整路径）。
    #[cfg(target_os = "android")]
    pub(crate) fn poll_android_save_results(&mut self) {
        while let Some(result) = crate::app_lifecycle::take_android_save_result() {
            if result.error.is_empty() {
                crate::ui::components::toast::success(crate::i18n::tr_fmt(
                    "已保存到路径{}",
                    &[result.path],
                ));
            } else {
                let message = match result.error.as_str() {
                    "permission_denied" => {
                        crate::i18n::tr_text("没有存储权限，无法保存到下载")
                    }
                    "source_missing" => crate::i18n::tr_text("本地文件不存在"),
                    "no_activity" => crate::i18n::tr_own("当前没有可用的窗口"),
                    other => format!("另存为失败：{other}"),
                };
                crate::ui::components::toast::error(message);
            }
        }
    }

    /// 聊天普通音频接入与资料音乐相同的 Rodio 播放器/队列/覆盖层。
    pub(crate) fn play_chat_audio(&mut self, message: &MessageView) {
        let chat_id = self.selected_chat.unwrap_or(0);
        let (mut tracks, mut index) = chat_music_playlist(&self.messages, message.id, chat_id)
            .unwrap_or_else(|| (Vec::new(), 0));
        if tracks.is_empty() {
            let Some(track) = music_track_from_message(message, chat_id) else {
                return;
            };
            tracks.push(track);
            index = 0;
        }
        // 只替换当前媒体会话，不关闭图片查看器/清空图集。
        self.media = None;
        self.media_viewer_open = false;
        self.media_frame_texture = None;
        self.media_ass_texture = None;
        self.start_music(tracks, index, false);
        if !self.mock && chat_id != 0 {
            self.request_chat_music_queue(chat_id, message.id);
        }
    }

    /// 直接用本地音频文件开播（投票创建弹窗的媒体方块「音乐」预览在用）。
    ///
    /// `play_inline` 不弹播放器覆盖层：预览只出声，界面仍留在投票弹窗上；
    /// 音频设备初始化失败时由 `poll_music_player_init` toast 出原因（V3 不静默），这里不再叠一条。
    pub(crate) fn play_local_audio(&mut self, path: &Path, title: &str) {
        // file_id / message_id / 时长都给 0：这是纯本地文件，不属于任何 TDLib 消息，
        // 真实时长由 rodio 解码后回填。
        let track = MusicTrack::new(0, 0, title, "", Duration::ZERO, 0).with_local_path(path);
        self.start_music(vec![track], 0, false);
    }

    /// 搜索当前会话最多 50 条音频，回来后补齐上一首/下一首队列。
    fn request_chat_music_queue(&mut self, chat_id: i64, selected_message_id: i64) {
        self.music_queue_generation = self.music_queue_generation.wrapping_add(1);
        let account_id = self.active_account_id().to_owned();
        let key = format!(
            "music_queue:{}:{chat_id}:{selected_message_id}:{}",
            account_id, self.music_queue_generation
        );
        self.music_queue_request = None;
        if self.queue.push(
            key.clone(),
            Priority::High,
            crate::tdlib::api::td_api::search_chat_messages(chat_id, String::new(), 0, 0, 50)
                .filter(crate::tdlib::api::td_api::SearchMessagesFilter::searchMessagesFilterAudio),
        ) {
            self.music_queue_request = Some(MusicQueueRequest {
                key,
                account_id,
                chat_id,
                selected_message_id,
            });
        }
    }

    /// `foundChatMessages` 的聊天音频分支；只补队列，不重启当前播放。
    pub(crate) fn on_chat_music_queue(&mut self, extra: &str, update: &Value) {
        let Some(request) = self.music_queue_request.clone() else {
            return;
        };
        if request.key != extra
            || request.account_id != self.active_account_id()
            || self.selected_chat != Some(request.chat_id)
        {
            return;
        }
        self.music_queue_request = None;
        let Some(player) = self.music_player.as_ref() else {
            return;
        };
        if !player
            .current()
            .is_some_and(|track| track.chat_id == request.chat_id)
        {
            return;
        }
        let Some(messages) = update.get("messages").and_then(Value::as_array) else {
            return;
        };
        let chat_title = self
            .chats
            .get(request.chat_id)
            .map(|chat| chat.title.clone());
        let mut list: Vec<MessageView> = messages
            .iter()
            .rev()
            .map(|message| {
                message_from_json_with_chat_title(message, &self.users, chat_title.as_deref())
            })
            .filter(|message| message.id != 0)
            .collect();
        list.sort_by_key(|message| message.id);
        let mut tracks: Vec<MusicTrack> = list
            .iter()
            .filter_map(|message| music_track_from_message(message, request.chat_id))
            .collect();
        if !tracks
            .iter()
            .any(|track| track.message_id == request.selected_message_id)
        {
            if let Some(current) = player.current() {
                tracks.push(current.clone());
                tracks.sort_by_key(|track| track.message_id);
            }
        }
        if let Some(player) = self.music_player.as_mut() {
            player.replace_playlist(tracks, request.selected_message_id);
        }
    }

    /// 把系统媒体键动作作用到播放器（Windows SMTC；其它平台队列恒为空）。
    ///
    /// 动作在 tick 之前应用，本帧的 tick / 绘制就能看到新状态（暂停、换歌、拖动进度），
    /// 所以不需要额外 request_repaint：App::ui 每帧末尾都会排下一次重绘
    ///（播放中 16ms，完全空闲也 200ms）。
    fn apply_media_commands(&mut self, commands: Vec<MediaCommand>) {
        if commands.is_empty() {
            return;
        }
        let Some(player) = self.music_player.as_mut() else {
            return;
        };
        for command in commands {
            match command {
                MediaCommand::Play => {
                    player.resume();
                    // Stop 会清掉 ended_armed（见 state.rs），之后 resume 不生效；
                    // 系统媒体面板的播放键必须真的开播，所以补一次 toggle_play。
                    if !player.playing {
                        player.toggle_play();
                    }
                }
                MediaCommand::Pause => player.pause(),
                MediaCommand::Stop => player.stop(),
                MediaCommand::Next => player.next(),
                MediaCommand::Previous => player.prev(),
                MediaCommand::Seek(seconds) => {
                    // 播放器只接受 0..1 比例；时长未知（0）时跳转没有意义，忽略。
                    let duration = player.duration.as_secs_f64();
                    if duration <= 0.0 {
                        continue;
                    }
                    player.seek((seconds / duration) as f32);
                }
            }
            eprintln!("[smtc] 媒体键已应用：{command:?}");
        }
    }

    /// 把播放器当前曲目发布到系统媒体控件（Windows SMTC / Android MediaSession）。
    ///
    /// 有播放器但没有曲目时发 None 清空系统会话；播放器整个不存在时不发
    ///（App 还没播过音乐，系统会话本来就空）。快照去重在 smtc 内部做，这里每帧调也没关系。
    /// 后台音乐 worker 走同一个发布函数（`music_player::publish_now_playing`）。
    fn publish_now_playing(&self) {
        let Some(player) = self.music_player.as_ref() else {
            return;
        };
        crate::ui::pages::music_player::publish_now_playing(player);
    }

    /// 每帧驱动音乐播放器：tick、下载请求、进度同步、事件处理。
    pub(crate) fn tick_music_player(&mut self) {
        self.poll_music_player_init();
        self.music_demo_hook();
        // 系统媒体控件：先取走媒体键动作再 tick，本帧 tick / 绘制拿到的是最新状态。
        // 没有播放器也要取——队列不能积压，TD_SMTC_TEST 的定时清理也挂在 poll_commands 里。
        let media_commands = crate::smtc::poll_commands();
        self.apply_media_commands(media_commands);
        if self.music_player.is_none() {
            return;
        }
        // 等待下载时每帧向调度器要文件；request_download 对同一 file_id 自身去重
        //（已排队/下载中返回 false），所以这里不需要额外状态。
        if let Some(download) = self
            .music_player
            .as_ref()
            .and_then(|player| player.download)
        {
            self.queue
                .request_download(download.file_id, Priority::Normal, self.clock);
        }
        let events = self
            .music_player
            .as_mut()
            .map(|player| player.tick())
            .unwrap_or_default();
        for event in events {
            self.handle_music_player_event(event);
        }
        // 播放器 UI/快捷键产生的偏好写回 Settings，由现有 Autosave 防抖落盘。
        if let Some(player) = self.music_player.as_ref() {
            self.settings.music_volume = player.volume;
            self.settings.music_repeat = match player.repeat {
                RepeatMode::None => crate::settings::MusicRepeatMode::None,
                RepeatMode::One => crate::settings::MusicRepeatMode::One,
                RepeatMode::All => crate::settings::MusicRepeatMode::All,
                RepeatMode::Shuffle => crate::settings::MusicRepeatMode::Shuffle,
            };
        }
        self.sync_profile_music_playing();
        // 最后把最新快照发布给系统媒体面板（内容没变时 smtc 内部直接返回，不调 WinRT）。
        self.publish_now_playing();
    }

    /// TDLib `updateFile` / `file` 对象 → 播放器进度 / 完成路径。
    pub(crate) fn note_music_file_update(&mut self, file: &Value) {
        let Some(update) = music_file_update_from_json(file) else {
            return;
        };
        if update.completed {
            if let Some(path) = update.path.as_deref() {
                self.note_music_file_ready(update.file_id, path);
            }
            return;
        }
        let Some(player) = self.music_player.as_mut() else {
            return;
        };
        if player.download.map(|download| download.file_id) != Some(update.file_id) {
            return;
        }
        if update.expected > 0 {
            player.set_download_progress(update.file_id, update.downloaded, update.expected);
        }
    }

    /// 资料页音乐卡：播放 / 暂停「保存的音乐」。
    ///
    /// 封面按钮按播放器真实状态分三种：正在播这首 → 只暂停；这首已暂停 → 从原位置继续；
    /// 换歌 / 首次播放 → 先拉该用户的整份资料音乐列表（`getUserProfileAudios`）再开播。
    pub(crate) fn play_profile_music(&mut self) {
        let Some(row) = self
            .profile_page
            .as_ref()
            .and_then(|data| data.saved_music.clone())
        else {
            return;
        };
        let action = match self.music_player.as_ref() {
            Some(player) => {
                let active = player.playing || player.downloading();
                profile_music_action(player.current(), &row, active)
            }
            // 播放器还没建好：首次点击必然是「换歌 / 首次播放」，交给异步初始化排队。
            None => ProfileMusicAction::Play,
        };
        match action {
            // 当前正在播这首：封面按钮只控制暂停。
            ProfileMusicAction::TogglePause => {
                if let Some(player) = self.music_player.as_mut() {
                    player.toggle_play();
                }
            }
            // 同一首已暂停：打开播放器并从暂停位置继续，避免从头重播。
            ProfileMusicAction::Resume => {
                if let Some(player) = self.music_player.as_mut() {
                    player.open_overlay();
                    player.toggle_play();
                }
            }
            // 没有歌 / 换了歌：播整份资料音乐（不是单曲），并直接打开播放器。
            ProfileMusicAction::Play => {
                let file_id = row.file_id.filter(|id| *id > 0).unwrap_or(0);
                self.play_profile_audios(file_id);
            }
        }
        // 下载等待也算「播放中」：卡片图标与播放意图一致（下载进度画在播放进度条的缓存段里）。
        let playing = self
            .music_player
            .as_ref()
            .is_some_and(|player| player.playing || player.downloading());
        self.profile_ui.music_playing = playing;
    }

    /// 资料页音乐卡其它区域：只打开播放器，不改变播放 / 暂停状态。
    ///
    /// 播放器里还没有任何曲目时才退化为「载入这个用户的整份资料音乐并打开」；已经在播别的歌
    /// 时保持那首歌和它的进度，只把覆盖层显示出来。
    pub(crate) fn open_profile_music_player(&mut self) {
        let Some(row) = self
            .profile_page
            .as_ref()
            .and_then(|data| data.saved_music.clone())
        else {
            return;
        };
        let has_current = self
            .music_player
            .as_ref()
            .and_then(|player| player.current())
            .is_some();
        if has_current {
            if let Some(player) = self.music_player.as_mut() {
                player.open_overlay();
            }
            let playing = self
                .music_player
                .as_ref()
                .is_some_and(|player| player.playing || player.downloading());
            self.profile_ui.music_playing = playing;
            return;
        }
        let file_id = row.file_id.filter(|id| *id > 0).unwrap_or(0);
        self.play_profile_audios(file_id);
    }

    /// 资料页音乐标签（或任意曲目列表）：播放当前资料页音乐列表的第 index 首。
    pub(crate) fn play_profile_music_item(
        &mut self,
        tab: crate::store::profile::ProfileTabKey,
        index: usize,
    ) {
        let Some(rows) = self.profile_music_rows(tab) else {
            return;
        };
        if rows.is_empty() {
            crate::ui::components::toast::info("资料页没有可播放的音乐");
            return;
        }
        let mut tracks = music_tracks_from_rows(&rows);
        if self
            .profile_page
            .as_ref()
            .is_some_and(|data| data.is_self())
        {
            for track in &mut tracks {
                *track = track.clone().with_profile_owned(true);
            }
        }
        self.start_music(tracks, index, true);
    }

    /// 当前资料页标签的曲目列表；非音乐标签返回 None（其它标签的音乐行为以后再加）。
    fn profile_music_rows(
        &self,
        tab: crate::store::profile::ProfileTabKey,
    ) -> Option<Vec<MusicRow>> {
        let data = self.profile_page.as_ref()?;
        match tab {
            crate::store::profile::ProfileTabKey::Music => Some(data.music.clone()),
            _ => None,
        }
    }

    /// 资料页音乐的 TDLib user id：自己的资料页用 getMe 的 id，其它用户 / 机器人 /
    /// 秘密聊天用 user id；群组 / 频道没有「保存的音乐」资料列表，返回 None。
    fn profile_music_user_id(&self) -> Option<i64> {
        use crate::store::profile::ProfileKind;
        let data = self.profile_page.as_ref()?;
        let id = match data.kind {
            ProfileKind::Own => self.self_user_id.unwrap_or(data.id),
            ProfileKind::User | ProfileKind::Bot | ProfileKind::Secret => data.id,
            _ => return None,
        };
        (id > 0).then_some(id)
    }

    /// 资料页音乐卡 / 卡片正文：按该用户的完整资料音乐列表播放。
    ///
    /// 列表已缓存就直接起播，否则先 `getUserProfileAudios`（limit 100），回包后再播。
    fn play_profile_audios(&mut self, start_file_id: i32) {
        let Some(user_id) = self.profile_music_user_id() else {
            // 群组 / 频道 / 没有用户 id 的资料页：保持卡片单曲行为。
            self.play_profile_music_single();
            return;
        };
        if let Some((cached_user, rows)) = self.profile_audios.as_ref() {
            if *cached_user == user_id && !rows.is_empty() {
                let rows = rows.clone();
                self.start_profile_audios(user_id, rows, start_file_id);
                return;
            }
        }
        // 同一用户的请求还在飞：重复点击不再排新请求，回包会统一开播。
        if self
            .profile_audios_request
            .as_ref()
            .is_some_and(|pending| pending.user_id == user_id)
        {
            return;
        }
        self.profile_audios_generation = self.profile_audios_generation.wrapping_add(1);
        let key = format!(
            "profile_audios:{user_id}:{}",
            self.profile_audios_generation
        );
        if !self.queue.push(
            key.clone(),
            Priority::High,
            crate::tdlib::api::td_api::get_user_profile_audios(user_id, 0, PROFILE_AUDIO_LIMIT),
        ) {
            return;
        }
        self.profile_audios_request = Some(ProfileAudiosRequest {
            key,
            user_id,
            start_file_id,
        });
    }

    /// `getUserProfileAudios` 的回复：缓存整份资料音乐并自动开播（
    /// `profileAudioUserId` + `setPlaylist(tracks, 0)`）。
    pub(crate) fn on_profile_audios(&mut self, extra: &str, update: &Value) {
        let Some(request) = self.profile_audios_request.clone() else {
            return;
        };
        if request.key != extra {
            return;
        }
        self.profile_audios_request = None;
        let rows = profile_audio_rows(update);
        if rows.is_empty() {
            // 服务端没有资料音乐列表：退回卡片单曲，点了至少还能播这一首。
            self.play_profile_music_single();
            return;
        }
        self.profile_audios = Some((request.user_id, rows.clone()));
        self.start_profile_audios(request.user_id, rows, request.start_file_id);
    }

    /// 把整份资料音乐列表交给播放器，并从 `start_file_id` 那首开始。
    fn start_profile_audios(&mut self, user_id: i64, rows: Vec<MusicRow>, start_file_id: i32) {
        let mut tracks = music_tracks_from_rows(&rows);
        if self.self_user_id == Some(user_id)
            || self
                .profile_page
                .as_ref()
                .is_some_and(|data| data.is_self())
        {
            for track in &mut tracks {
                *track = track.clone().with_profile_owned(true);
            }
        }
        let index = profile_audio_start(&tracks, start_file_id);
        self.start_music(tracks, index, true);
    }

    /// 单曲兜底：服务端没有资料音乐列表 / 群组频道资料页时，仍按卡片这首播放。
    fn play_profile_music_single(&mut self) {
        let Some(row) = self
            .profile_page
            .as_ref()
            .and_then(|data| data.saved_music.clone())
        else {
            return;
        };
        let mut track = music_track_from_row(&row);
        if self
            .profile_page
            .as_ref()
            .is_some_and(|data| data.is_self())
        {
            track = track.with_profile_owned(true);
        }
        self.start_music(vec![track], 0, true);
    }

    /// 资料音乐被增删 / 换账户：丢掉缓存，下次点卡片按最新列表重新拉。
    pub(crate) fn invalidate_profile_audios(&mut self) {
        self.profile_audios = None;
        self.profile_audios_request = None;
    }

    /// 开始播放；播放器还没建好时排队第一个请求，并在后台线程建音频输出。
    fn start_music(&mut self, tracks: Vec<MusicTrack>, index: usize, open_overlay: bool) {
        if tracks.is_empty() {
            return;
        }
        if let Some(player) = self.music_player.as_mut() {
            if open_overlay {
                player.play(tracks, index);
            } else {
                player.play_inline(tracks, index);
            }
            return;
        }
        self.music_pending_play = Some(if open_overlay {
            MusicStartRequest::Play { tracks, index }
        } else {
            MusicStartRequest::Inline { tracks, index }
        });
        self.begin_music_player_init();
    }

    /// 后台创建音频输出。
    ///
    /// Android 的 AAudio 建流 / 等待流进入 Starting 都是阻塞调用（cpal 单次等待上限 2s），
    /// 在 UI 线程做会让整个界面无响应；这里把设备创建完全移出 UI 线程，
    /// `tick_music_player` 用 `try_recv` 非阻塞取结果。
    fn begin_music_player_init(&mut self) {
        if self.music_player.is_some() || self.music_player_init.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let volume = self.settings.music_volume;
        let repeat = match self.settings.music_repeat {
            crate::settings::MusicRepeatMode::None => RepeatMode::None,
            crate::settings::MusicRepeatMode::One => RepeatMode::One,
            crate::settings::MusicRepeatMode::All => RepeatMode::All,
            crate::settings::MusicRepeatMode::Shuffle => RepeatMode::Shuffle,
        };
        let spawned = std::thread::Builder::new()
            .name("music-audio-init".to_owned())
            .spawn(move || {
                let initial = MusicPlayerState::try_default()
                    .map(|mut player| {
                        player.set_volume(volume);
                        player.set_repeat(repeat);
                        // 边下边播：聊天音频有 file_size 时直接走 TDLib 流式源，不等整文件下载完。
                        player.set_stream_factory(Box::new(|file_id, size| {
                            let source: std::sync::Arc<
                                dyn crate::tdlib::stream_source::ByteSource,
                            > = std::sync::Arc::new(
                                crate::tdlib::file_stream::shared().source(file_id, size),
                            );
                            source
                        }));
                        player
                    })
                    .map_err(|error| error.to_string());
                let _ = tx.send(initial);
                crate::app_lifecycle::wake_ui();
            });
        match spawned {
            Ok(_) => self.music_player_init = Some(rx),
            Err(error) => {
                self.music_pending_play = None;
                crate::ui::components::toast::error(format!("音频设备不可用：{error}"));
            }
        }
    }

    /// 每帧非阻塞收一次音频初始化结果；成功就把排队中的播放请求接上。
    fn poll_music_player_init(&mut self) {
        let Some(receiver) = self.music_player_init.as_ref() else {
            return;
        };
        let outcome = match receiver.try_recv() {
            Ok(outcome) => outcome,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("音频初始化线程已退出".to_owned())
            }
        };
        self.music_player_init = None;
        match outcome {
            Ok(player) => {
                self.music_player = Some(player);
                if let Some(request) = self.music_pending_play.take() {
                    if let Some(player) = self.music_player.as_mut() {
                        request.apply(player);
                    }
                }
                self.sync_profile_music_playing();
            }
            Err(error) => {
                self.music_pending_play = None;
                crate::ui::components::toast::error(format!("音频设备不可用：{error}"));
            }
        }
    }

    /// 资料页音乐卡图标跟随真实播放器状态（覆盖层里暂停 / 自然播完也会同步）。
    fn sync_profile_music_playing(&mut self) {
        if self.profile_page.is_none() {
            return;
        }
        let playing = self
            .music_player
            .as_ref()
            .is_some_and(|player| player.playing || player.downloading());
        self.profile_ui.music_playing = playing;
    }

    fn music_demo_hook(&mut self) {
        if self.music_player.is_some() || self.view != AuthView::Main {
            return;
        }
        static ATTEMPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if ATTEMPTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let Some(raw) = std::env::var_os(MUSIC_DEMO_ENV) else {
            return;
        };
        let mut tracks = music_demo_tracks(&raw.to_string_lossy());
        if tracks.is_empty() {
            return;
        }
        // 纯界面截图可用 TD_MUSIC_COVER 指定一张本地专辑图；正式播放仍只使用 TDLib/本地音频。
        if let Some(cover_path) = std::env::var_os("TD_MUSIC_COVER")
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_file())
        {
            for track in &mut tracks {
                track.cover = Some(crate::store::models::AvatarPhoto {
                    id: 0,
                    file_id: 0,
                    local_path: Some(cover_path.clone()),
                    mini: None,
                });
            }
        }
        self.start_music(tracks, 0, true);
    }
}

/// 解析 `TD_MUSIC_DEMO`（分号分隔多个本地路径）→ 播放器曲目；不存在的路径跳过。
fn music_demo_tracks(raw: &str) -> Vec<MusicTrack> {
    raw.split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .map(|path| {
            let title = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .filter(|stem| !stem.is_empty())
                .unwrap_or_else(|| "本地样例".to_owned());
            let mut track = MusicTrack::new(0, 0, title, "本地样例", Duration::ZERO, 0);
            track = track.with_local_path(path);
            track
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::message::FileItem;
    use crate::store::models::AvatarPhoto;
    use crate::store::profile::MusicRow;

    fn row(
        title: &str,
        performer: &str,
        duration: u32,
        file_id: Option<i32>,
        message_id: Option<i64>,
    ) -> MusicRow {
        MusicRow {
            title: title.to_owned(),
            performer: performer.to_owned(),
            duration,
            cover: None::<AvatarPhoto>,
            file_id,
            file_size: 0,
            message_id,
            chat_id: None,
        }
    }

    #[test]
    fn profile_audios_parse_full_list() {
        let update = serde_json::json!({
            "@type": "audios",
            "total_count": 3,
            "audios": [
                {
                    "title": "城市夜航",
                    "performer": "林晚",
                    "duration": 214,
                    "file_name": "night.mp3",
                    "audio": { "id": 11 }
                },
                {
                    "title": "",
                    "performer": "",
                    "duration": 60,
                    "file_name": "fallback.mp3",
                    "audio": { "id": 22 }
                },
                {
                    "title": "第三首",
                    "performer": "未知",
                    "duration": 33,
                    "audio": { "id": 33 }
                }
            ]
        });
        let rows = profile_audio_rows(&update);
        assert_eq!(rows.len(), 3, "整份资料音乐列表都要进播放器");
        assert_eq!(rows[0].file_id, Some(11));
        assert_eq!(rows[0].title, "城市夜航");
        // 没有 title 时退回 file_name（TDLib 音频对象的口径）。
        assert_eq!(rows[1].title, "fallback.mp3");
        assert_eq!(rows[1].file_id, Some(22));
        assert_eq!(rows[2].file_id, Some(33));
    }

    #[test]
    fn profile_audios_without_list_yields_no_rows() {
        let empty = serde_json::json!({ "@type": "audios", "total_count": 0, "audios": [] });
        assert!(profile_audio_rows(&empty).is_empty());
        // 错误响应或缺少 audios 字段时也不能 panic。
        assert!(profile_audio_rows(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn profile_audio_start_prefers_clicked_track() {
        let tracks = vec![
            MusicTrack::new(11, 0, "A", "P", Duration::from_secs(10), 0),
            MusicTrack::new(22, 0, "B", "Q", Duration::from_secs(20), 0),
        ];
        assert_eq!(profile_audio_start(&tracks, 22), 1);
        // 卡片曲目不在列表里（userFullInfo 与列表不同步）：从第一首开始。
        assert_eq!(profile_audio_start(&tracks, 99), 0);
        assert_eq!(profile_audio_start(&tracks, 0), 0);
        assert_eq!(profile_audio_start(&[], 11), 0);
    }

    #[test]
    fn row_to_track_keeps_identity_and_metadata() {
        let track = music_track_from_row(&row("城市夜航", "林晚", 214, Some(4242), Some(99)));
        assert_eq!(track.file_id, 4242);
        assert_eq!(track.message_id, 99);
        assert_eq!(track.title, "城市夜航");
        assert_eq!(track.performer, "林晚");
        assert_eq!(track.duration, Duration::from_secs(214));
        // 未下载过的 file_id 不带本地路径：交给播放器等待 TDLib 下载。
        assert!(track.local_path.is_none());
    }

    #[test]
    fn row_without_file_id_is_marked_unplayable() {
        let track = music_track_from_row(&row("旧数据", "未知", 180, None, None));
        assert_eq!(track.file_id, 0);
        assert_eq!(track.message_id, 0);
        // file_id=0 且没有本地路径：播放器会给出明确错误（见 music_player 单测）。
        assert!(track.local_path.is_none());
    }

    #[test]
    fn chat_audio_queue_keeps_order_metadata_and_selected_index() {
        let mut first = MessageView::default();
        first.id = 101;
        first.content = MessageContent::File(FileItem {
            audio: true,
            title: "夜航".into(),
            performer: "林晚".into(),
            duration: 210,
            file_id: 11,
            size: 4096,
            ..Default::default()
        });
        let mut second = MessageView::default();
        second.id = 102;
        second.content = MessageContent::File(FileItem {
            audio: true,
            title: String::new(),
            name: "fallback.mp3".into(),
            performer: "Aurora".into(),
            duration: 180,
            file_id: 12,
            size: 3072,
            ..Default::default()
        });
        let mut text = MessageView::default();
        text.id = 103;
        text.content = MessageContent::Text(Default::default());

        let (tracks, index) = chat_music_playlist(&[first, second, text], 102, -77).unwrap();
        assert_eq!(index, 1);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].title, "夜航");
        assert_eq!(tracks[0].performer, "林晚");
        assert_eq!(tracks[0].chat_id, -77);
        assert_eq!(tracks[0].file_id, 11);
        assert_eq!(tracks[0].duration, Duration::from_secs(210));
        assert_eq!(tracks[1].title, "fallback.mp3");
        assert_eq!(tracks[1].message_id, 102);
    }

    #[test]
    fn profile_playlist_keeps_row_order_and_index() {
        let rows = vec![
            row("一", "A", 10, Some(3), Some(30)),
            row("二", "B", 20, Some(1), Some(10)),
            row("三", "C", 30, Some(2), None),
        ];
        let tracks = music_tracks_from_rows(&rows);
        assert_eq!(
            tracks.iter().map(|track| track.file_id).collect::<Vec<_>>(),
            vec![3, 1, 2]
        );
        assert_eq!(tracks[1].message_id, 10);
        assert_eq!(tracks[2].message_id, 0);
    }

    #[test]
    fn empty_profile_playlist_produces_no_tracks() {
        assert!(music_tracks_from_rows(&[]).is_empty());
    }

    #[test]
    fn profile_card_toggles_only_the_same_track() {
        let current = music_track_from_row(&row("城市夜航", "林晚", 214, Some(7), Some(1)));
        let same = row("城市夜航", "林晚", 214, Some(7), Some(1));
        let other_file = row("城市夜航", "林晚", 214, Some(8), Some(2));
        // 同一 file_id、标题被元数据刷新过：仍视为同一首（file_id 是权威身份）。
        let retitled = row("Night Drive", "Aurora", 187, Some(7), Some(1));
        assert_eq!(
            profile_music_action(Some(&current), &same, true),
            ProfileMusicAction::TogglePause
        );
        assert_eq!(
            profile_music_action(Some(&current), &same, false),
            ProfileMusicAction::Resume
        );
        assert_eq!(
            profile_music_action(Some(&current), &other_file, true),
            ProfileMusicAction::Play
        );
        assert_eq!(
            profile_music_action(Some(&current), &retitled, false),
            ProfileMusicAction::Resume
        );
        assert_eq!(
            profile_music_action(None, &same, false),
            ProfileMusicAction::Play
        );
    }

    #[test]
    fn profile_card_falls_back_to_title_when_file_ids_are_missing() {
        let current = music_track_from_row(&row("旧数据", "未知", 180, None, None));
        assert_eq!(
            profile_music_action(
                Some(&current),
                &row("旧数据", "未知", 180, None, None),
                true
            ),
            ProfileMusicAction::TogglePause
        );
        assert_eq!(
            profile_music_action(
                Some(&current),
                &row("另一首", "未知", 180, None, None),
                true
            ),
            ProfileMusicAction::Play
        );
    }

    #[test]
    fn file_update_parses_progress_and_completion() {
        let progress = serde_json::json!({
            "id": 42,
            "size": 0,
            "expected_size": 1000,
            "local": { "path": "C:/tmp/42.mp3.part", "downloaded_size": 250, "is_downloading_completed": false }
        });
        let update = music_file_update_from_json(&progress).expect("file 对象应能归一");
        assert_eq!(update.file_id, 42);
        assert!(!update.completed);
        assert_eq!(update.downloaded, 250);
        assert_eq!(update.expected, 1000);

        let completed = serde_json::json!({
            "id": 42,
            "size": 1000,
            "expected_size": 1000,
            "local": { "path": "C:/tmp/42.mp3", "downloaded_size": 1000, "is_downloading_completed": true }
        });
        let update = music_file_update_from_json(&completed).expect("file 对象应能归一");
        assert!(update.completed);
        assert_eq!(
            update.path.as_deref(),
            Some(std::path::Path::new("C:/tmp/42.mp3"))
        );
        assert_eq!(update.expected, 1000);
    }

    #[test]
    fn file_update_rejects_invalid_ids_and_falls_back_to_size() {
        assert!(music_file_update_from_json(&serde_json::json!({ "id": 0 })).is_none());
        assert!(music_file_update_from_json(&serde_json::json!({ "id": -3 })).is_none());
        assert!(music_file_update_from_json(&serde_json::json!({ "size": 10 })).is_none());
        // expected_size 缺失 / 非正数时用 size 兜底；两者都没有就不画百分比。
        let update = music_file_update_from_json(&serde_json::json!({
            "id": 5,
            "size": 800,
            "expected_size": 0,
            "local": { "downloaded_size": 400 }
        }))
        .expect("file 对象应能归一");
        assert_eq!(update.expected, 800);
        assert_eq!(update.downloaded, 400);
        assert!(update.path.is_none());
        assert!(!update.completed);
    }

    #[test]
    fn demo_env_splits_paths_and_skips_missing_files() {
        // 不存在的路径被跳过；分号分隔的空段也忽略（真实文件在截图流程里由外部生成）。
        assert!(music_demo_tracks("").is_empty());
        assert!(music_demo_tracks("; ;").is_empty());
        assert!(music_demo_tracks("Z:/definitely-missing-tdeeeg-demo.mp3").is_empty());
    }
}
