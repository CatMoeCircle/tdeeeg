//! 故事（Stories）业务接线：打开 / 关闭播放器、每帧绘制覆盖层、发布 UI 快照、
//! 调试钩子与 TDLib 请求。
//!
//! 渲染层在 ui::overlays::story_viewer / ui::components::story_ring；数据在 store::stories。
//! 本文件只做「App 状态 → UI 输入」和「UI 动作 → App 业务」的转换：
//! - 资料页 hero 环 / 故事标签网格 → open_stories_from_profile
//! - 会话列表行头像环 / 列表顶部「更多动态」横条 / 标题栏叠加 → open_stories_for_chat
//! - 播放器动作 → 标记已看 / 删除（未接来回调） / 复制 / 提示未接入
//!
//! 媒体播放：
//! - 视频故事走 `MediaSession`（TDLib Range 流 + GStreamer），边下边播，不用等整文件落盘；
//! - 照片故事按 `photo_tiers` 分档渐进：小档先上屏，原图落盘后自动替换；
//! - 进度条按真实播放位置走，播完（EOS）由 App 推进到下一条；按住暂停同时暂停解码。

use super::*;

use crate::store::models::ChatKind;
use crate::store::stories::{StoryCardEntry, StoryCardState, StoryItem, StoryKind};
use crate::tdlib::api::td_api as td;
use crate::tdlib::media::playback::{MediaSession, SessionKind};
use crate::tdlib::media::types::PlayerEvent;
use crate::ui::overlays::story_viewer::{MediaView, StoryPoster};
use eframe::egui::Ui;

/// 视频故事的流式播放会话（播放器同时只有一条）。
///
/// 复用消息视频的 `MediaSession`：TDLib Range 流 → 本地 Range 服务 → GStreamer，
/// 帧由本模块从 appsink 拉出并上传成 egui 贴图。切条 / 关闭时整条丢弃。
pub(crate) struct StoryPlayback {
    /// 归属（会话 id, 故事 id）：和当前条目不一致就重建
    key: (i64, i32),
    session: MediaSession,
    texture: Option<eframe::egui::TextureHandle>,
    size: [u32; 2],
    /// 上一次设置过的音量（避免每帧回调 GStreamer）
    volume: f32,
    /// 首帧已到（首帧前画封面 + 转圈）
    started: bool,
    /// 建会话 / 解码错误：之后退回封面，不再重试
    error: Option<String>,
    /// 调试计数（TD_TRACE 下每 30 帧打一条状态）
    ticks: u64,
    frames: u64,
    /// 上一次看到的播放位置与时间：位置不再前进即视为中途缓冲（画面上扫光）。
    last_position: i64,
    last_progress_at: std::time::Instant,
}

impl StoryPlayback {
    /// 应用从后台回来：后台期间被停住的视频故事落到暂停态（返回是否发生了暂停）。
    pub(crate) fn pause_if_backgrounded(&mut self) -> bool {
        self.session.pause_if_backgrounded()
    }
}
impl App {
    /// 每帧调用（egui_ui 的 ui() 末尾、Toast 之前）：消费会话列表里登记的头像环点击，
    /// 然后绘制全屏播放器覆盖层。返回是否有可见覆盖层（调试用）。
    pub(crate) fn story_frame(&mut self, ui: &mut Ui) -> bool {
        self.story_debug_hooks();
        self.story_bootstrap();
        self.publish_story_snapshot();
        if let Some(chat_id) = crate::ui::components::story_ring::take_pending_open() {
            self.open_stories_for_chat(chat_id);
        }
        self.sync_story_opened();
        if !self.story_viewer.open {
            self.stop_story_media();
            return false;
        }
        self.tick_story_media(ui);
        // 会话贴图借 story_media，播放器借 story_viewer：两个字段分开借。
        let current_key = self
            .story_viewer
            .current()
            .map(|item| (self.story_viewer.poster.chat_id, item.story_id));
        let stream = self.story_media.as_ref().and_then(|playback| {
            // 切条那一帧会话还是旧的：宁可不画，也别把上一条的帧铺到新条目上。
            if Some(playback.key) != current_key {
                return None;
            }
            Some(MediaView {
                texture: playback.texture.as_ref(),
                size: playback.size,
                // 加载态：首帧没到、GStreamer 报缓冲、或播放位置卡住 900ms
                // （中途缓冲）——播放器据此在封面 / 停住的帧上打扫光。
                buffering: playback.error.is_none()
                    && (playback.texture.is_none()
                        || playback.session.buffering < 100
                        || (playback.session.is_playing()
                            && playback.last_progress_at.elapsed()
                                > std::time::Duration::from_millis(900))),
                load_percent: playback.session.load_percent(),
            })
        });
        let actions =
            crate::ui::overlays::story_viewer::show(ui, &mut self.story_viewer, stream.as_ref());
        for action in actions {
            self.handle_story_action(ui.ctx(), action);
        }
        if !self.story_viewer.open {
            self.stop_story_media();
            return false;
        }
        if self
            .story_media
            .as_ref()
            .is_some_and(|playback| playback.session.wants_animation())
        {
            // 视频在播时每帧都要重绘（appsink 新帧 + 进度条）。
            ui.ctx().request_repaint();
        }
        self.story_viewer.open
    }

    /// 播放器当前条目 → TDLib 的 openStory / closeStory。
    ///
    /// 不通知 TDLib 时故事既不会上报已看，部分媒体也不会开始按需下载；切条时先关旧的
    /// 再开新的，关闭播放器时收尾。
    fn sync_story_opened(&mut self) {
        let current = if self.story_viewer.open {
            self.story_viewer
                .current()
                .map(|item| (self.story_viewer.poster.chat_id, item.story_id))
        } else {
            None
        }
        .filter(|(chat_id, _)| *chat_id != 0);
        if self.story_opened == current {
            return;
        }
        if let Some((chat_id, story_id)) = self.story_opened.take() {
            if !self.mock {
                self.queue.push(
                    format!("story_close:{chat_id}:{story_id}"),
                    Priority::Normal,
                    td::close_story(chat_id, story_id),
                );
            }
        }
        if let Some((chat_id, story_id)) = current {
            if !self.mock {
                self.queue.push(
                    format!("story_open:{chat_id}:{story_id}"),
                    Priority::Normal,
                    td::open_story(chat_id, story_id),
                );
            }
            self.story_opened = Some((chat_id, story_id));
        }
    }

    /// 视频故事流式播放：切条时重建会话、每帧拉帧、按播放位置推进进度条。
    fn tick_story_media(&mut self, ui: &mut Ui) {
        let Some(item) = self.story_viewer.current().cloned() else {
            self.stop_story_media();
            return;
        };
        let key = (self.story_viewer.poster.chat_id, item.story_id);
        let wanted = item.kind == StoryKind::Video && item.video.is_some();
        let stale = self
            .story_media
            .as_ref()
            .map(|playback| playback.key != key)
            .unwrap_or(true);
        if !wanted {
            self.story_media = None;
        } else if stale {
            self.start_story_media(&item, key);
        }
        let Some(playback) = self.story_media.as_mut() else {
            return;
        };

        let paused = self.story_viewer.paused;
        let muted = self.story_viewer.muted;
        let mut ended = false;
        {
            let session = &mut playback.session;
            for event in session.poll() {
                match event {
                    PlayerEvent::Error(message) => {
                        playback.error = Some(message.clone());
                        crate::ui::components::toast::error(message);
                    }
                    PlayerEvent::EndOfStream => ended = true,
                    _ => {}
                }
            }
            crate::app::media::sync_video_output_size(ui, session);
            if let Some(frame) = session.pull_frame() {
                let image = frame.image;
                match playback.texture.as_mut() {
                    Some(texture) => texture.set(image, eframe::egui::TextureOptions::LINEAR),
                    None => {
                        playback.texture = Some(ui.ctx().load_texture(
                            "story-video-frame",
                            image,
                            eframe::egui::TextureOptions::LINEAR,
                        ));
                    }
                }
                if let Some(texture) = playback.texture.as_ref() {
                    let [width, height] = texture.resolution();
                    playback.size = [width as u32, height as u32];
                }
                // 纹理已更新：故事层接下来本帧就会画出这一帧，此时才允许走起播时钟。
                session.mark_frame_presented();
                playback.started = true;
                playback.frames = playback.frames.wrapping_add(1);
            }
            if paused {
                if session.is_playing() {
                    let _ = session.pause();
                }
            } else if !session.is_playing() && playback.error.is_none() {
                let _ = session.toggle();
            }
            let target = if muted { 0.0 } else { 0.7 };
            if (playback.volume - target).abs() > 0.001 {
                let _ = session.set_volume(target);
                playback.volume = target;
            }
            let position = session.position_ms();
            if position != playback.last_position {
                playback.last_position = position;
                playback.last_progress_at = std::time::Instant::now();
            }
            if std::env::var_os("TD_TRACE").is_some() {
                playback.ticks = playback.ticks.wrapping_add(1);
                if playback.ticks % 30 == 0 {
                    eprintln!(
                        "[story] tick playing={} pos={} dur={} buffering={} started={} frames={} err={:?} load={:?}",
                        playback.session.is_playing(),
                        playback.session.position_ms(),
                        playback.session.duration_ms(),
                        playback.session.buffering,
                        playback.started,
                        playback.frames,
                        playback.error,
                        playback.session.load_percent()
                    );
                }
            }
        }

        if ended {
            self.advance_story_after_video();
            return;
        }
        if let Some(playback) = self.story_media.as_ref() {
            let duration = playback.session.duration_ms();
            if duration > 0 {
                let position = playback.session.position_ms();
                self.story_viewer.progress = (position as f32 / duration as f32).clamp(0.0, 1.0);
            }
        }
    }

    /// 建一条 TDLib 流式视频会话（失败时退回封面 + toast）。
    fn start_story_media(&mut self, item: &StoryItem, key: (i64, i32)) {
        self.story_media = None;
        let Some(file) = item.video.clone() else {
            return;
        };
        // 已缓存到本地就直接播（isFileReady 分支），否则走 TDLib 流。
        let local = file
            .local_path
            .clone()
            .or_else(|| crate::store::media_files::get(file.file_id))
            .filter(|path| path.is_file());
        // 没有本地文件又没有总大小：建不出 Range 流（极少数），保持封面。
        if local.is_none() && (file.file_id <= 0 || file.size == 0) {
            return;
        }
        let runtime = crate::paths::media_runtime_dir();
        let title = self.story_viewer.poster.title.clone();
        if std::env::var_os("TD_TRACE").is_some() {
            eprintln!(
                "[story] session id={} file_id={} size={} local={}",
                key.1,
                file.file_id,
                file.size,
                local.is_some()
            );
        }
        let result = match local {
            Some(path) => {
                MediaSession::local(SessionKind::Video, key.1 as i64, title, &path, &runtime)
            }
            None => MediaSession::tdlib(
                SessionKind::Video,
                key.1 as i64,
                title,
                file.file_id,
                file.size,
                &runtime,
            ),
        };
        match result {
            Ok(session) => {
                self.story_media = Some(StoryPlayback {
                    key,
                    session,
                    texture: None,
                    size: [1, 1],
                    volume: 0.7,
                    started: false,
                    error: None,
                    ticks: 0,
                    frames: 0,
                    last_position: 0,
                    last_progress_at: std::time::Instant::now(),
                });
            }
            Err(error) => crate::ui::components::toast::error(error),
        }
    }

    /// 播放器收起 / 切到非视频条目时丢弃流式会话（Range 服务与 GStreamer 管线一起释放）。
    pub(crate) fn stop_story_media(&mut self) {
        self.story_media = None;
    }

    /// 视频播完：下一条（进度条不再按固定时长走，推进由 EOS 驱动）。
    fn advance_story_after_video(&mut self) {
        self.story_media = None;
        if self.story_viewer.items.len() <= 1 || !self.story_viewer.advance() {
            self.story_viewer.close();
            return;
        }
        let viewed = self.story_viewer.current().map(|item| item.story_id);
        let chat_id = self.story_viewer.poster.chat_id;
        if let Some(story_id) = viewed {
            // 自己看自己 / 资料页（chat_id = 0）不发已读，和 Action::Viewed 一致。
            if chat_id != 0 {
                self.story_store.mark_viewed(chat_id, story_id);
            }
        }
    }

    /// 示例数据构建：灌入演示故事（自己 3 段 + 未读 / 已看 / 直播）。
    #[cfg(feature = "demo")]
    pub(crate) fn seed_demo_stories(&mut self) {
        self.story_store = crate::store::stories::demo();
        // 调试钩子：TD_STORY_VIDEO=<本地 mp4> 把每段演示故事的首条换成真正的视频，
        // 用来截图验收播放器「流式帧 + 进度条 + 播完自动切条」。
        if let Ok(path) = std::env::var("TD_STORY_VIDEO") {
            let path = std::path::PathBuf::from(path);
            if path.is_file() {
                for id in self.story_store.ordered_chat_ids() {
                    let mut items = self.story_store.items(id);
                    if let Some(item) = items.first_mut() {
                        item.kind = crate::store::stories::StoryKind::Video;
                        item.video = Some(crate::store::stories::StoryMediaFile {
                            file_id: 0,
                            size: 0,
                            width: 0,
                            height: 0,
                            local_path: Some(path.clone()),
                        });
                        if item.duration <= 0.0 {
                            item.duration = 8.0;
                        }
                        self.story_store.replace_items(id, items.clone());
                    }
                }
            }
        }
        // 调试钩子：TD_STORY_PHOTO=<本地图片> 把每段演示故事首条换成照片，用来验收
        // 「封面 object-cover 裁切」是否被拉伸（放一张正圆图，画成椭圆就是拉伸）。
        if let Ok(path) = std::env::var("TD_STORY_PHOTO") {
            let path = std::path::PathBuf::from(path);
            if path.is_file() {
                for id in self.story_store.ordered_chat_ids() {
                    let mut items = self.story_store.items(id);
                    if let Some(item) = items.first_mut() {
                        item.kind = crate::store::stories::StoryKind::Photo;
                        item.photo = Some(crate::store::models::AvatarPhoto {
                            id: 0,
                            mini: None,
                            file_id: 0,
                            file_unique_id: String::new(),
                            local_path: Some(path.clone()),
                            has_animation: false,
                            animation: None,
                        });
                        item.photo_tiers.clear();
                        self.story_store.replace_items(id, items.clone());
                    }
                }
            }
        }
        // 会话标题 / 配色以会话表为准（demo 种子里的标题是兜底）。
        let ids = self.story_store.ordered_chat_ids();
        for id in ids {
            if let Some(chat) = self.chats.get(id) {
                self.story_store.set_identity(
                    id,
                    chat.title.clone(),
                    chat.accent,
                    chat.photo.clone(),
                );
            }
        }
    }

    /// 打开某会话的活跃故事（聊天列表头像环 / 「更多动态」横条 / 标题栏叠加共用）。
    pub(crate) fn open_stories_for_chat(&mut self, chat_id: i64) {
        self.open_stories_for_chat_at(chat_id, None, None);
    }

    /// 打开某会话的故事并定位到指定条目（`None` = 第一条，保持原有圆环打开行为）。
    fn open_stories_for_chat_at(
        &mut self,
        chat_id: i64,
        target_story_id: Option<i32>,
        fallback: Option<&crate::store::message::StoryPublisher>,
    ) {
        let mut items = self.story_store.items(chat_id);
        if items.is_empty() {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.no_stories_in_this_chat_yet",
            ));
            return;
        }
        let poster = self.story_poster_for(chat_id, fallback);
        // 贴纸区域 / 转帖来源的标题与头像：统一在打开播放器前回填。
        let area_ids: Vec<i64> = items.iter().flat_map(|item| item.area_chat_ids()).collect();
        let area_targets = self.story_area_targets(&area_ids);
        for item in &mut items {
            item.fill_area_targets(&area_targets);
        }
        let index = target_story_id
            .and_then(|story_id| items.iter().position(|item| item.story_id == story_id))
            .unwrap_or(0);
        self.story_viewer.open(poster, items, index);
        self.mark_viewer_current_viewed();
    }

    /// 构造播放器的发布者信息（会话表优先，取不到时用消息卡片带来的兜底）。
    fn story_poster_for(
        &mut self,
        chat_id: i64,
        fallback: Option<&crate::store::message::StoryPublisher>,
    ) -> StoryPoster {
        let (mut title, mut accent, mut photo, is_bot, is_group) = match self.chats.get(chat_id) {
            Some(chat) => (
                chat.title.clone(),
                chat.accent,
                chat.photo.clone(),
                chat.kind == ChatKind::Bot,
                matches!(chat.kind, ChatKind::Channel | ChatKind::Group),
            ),
            None => {
                let entry = self.story_store.chat(chat_id);
                (
                    entry.map(|entry| entry.title.clone()).unwrap_or_default(),
                    entry.map(|entry| entry.accent).unwrap_or(0),
                    entry.and_then(|entry| entry.photo.clone()),
                    false,
                    false,
                )
            }
        };
        if title.trim().is_empty() {
            if let Some(fallback) = fallback {
                title = fallback.title.clone();
                accent = fallback.accent;
                if fallback.photo.is_some() || photo.is_none() {
                    photo = fallback.photo.clone();
                }
            }
        } else if photo.is_none() {
            if let Some(fallback) = fallback {
                photo = fallback.photo.clone();
            }
        }
        let is_self = self.story_store.self_chat_id() == Some(chat_id);
        // 公开用户名是「复制链接」的唯一输入：私聊从 users 表取，取不到就保持 None，
        // 播放器据此不渲染该菜单项（V1：入口可见性由数据层判定）。
        let resolved = self.resolve_story_username(chat_id);
        self.story_store.set_username(chat_id, resolved);
        let username = self.story_store.story_username(chat_id).map(str::to_owned);
        let poster = StoryPoster {
            chat_id,
            title,
            accent,
            photo,
            is_self,
            is_bot,
            is_channel_or_group: is_group,
            username,
        };
        poster
    }

    /// 某会话在贴纸区域 / 转帖来源里的展示信息：优先用户表，其次会话表。
    fn story_chat_target(&self, chat_id: i64) -> Option<crate::store::stories::StoryAreaTarget> {
        let chat = self
            .chats
            .get(chat_id)
            .or_else(|| self.archived_chats.iter().find(|chat| chat.id == chat_id));
        if let Some(chat) = chat {
            if let Some(user) = chat.user_id.and_then(|user_id| self.users.get(&user_id)) {
                return Some(crate::store::stories::StoryAreaTarget {
                    title: user.display(),
                    accent: user.accent,
                    photo: user.photo.clone(),
                    is_channel: false,
                });
            }
            if !chat.title.trim().is_empty() || chat.photo.is_some() {
                return Some(crate::store::stories::StoryAreaTarget {
                    title: chat.title.clone(),
                    accent: chat.accent,
                    photo: chat.photo.clone(),
                    is_channel: chat.kind == ChatKind::Channel,
                });
            }
        }
        if let Some(user) = self.users.get(&chat_id) {
            return Some(crate::store::stories::StoryAreaTarget {
                title: user.display(),
                accent: user.accent,
                photo: user.photo.clone(),
                is_channel: false,
            });
        }
        None
    }

    /// 批量解析区域目标会话的展示信息。
    fn story_area_targets(
        &self,
        ids: &[i64],
    ) -> HashMap<i64, crate::store::stories::StoryAreaTarget> {
        let mut targets = HashMap::new();
        for id in ids {
            if *id == 0 || targets.contains_key(id) {
                continue;
            }
            if let Some(target) = self.story_chat_target(*id) {
                targets.insert(*id, target);
            }
        }
        targets
    }

    /// 资料页 hero 环 / 「故事」标签网格点击：用资料页自己的动态列表打开播放器。
    pub(crate) fn open_stories_from_profile(&mut self, archived: bool, index: usize) {
        let Some(data) = self.profile_page.clone() else {
            return;
        };
        let tiles = if archived {
            &data.archived_stories
        } else {
            &data.stories
        };
        if tiles.is_empty() {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.no_stories_on_this_profile_yet",
            ));
            return;
        }
        let items: Vec<StoryItem> = tiles.iter().map(StoryItem::from_profile_tile).collect();
        if std::env::var_os("TD_TRACE").is_some() {
            for item in &items {
                eprintln!(
                    "[story] open id={} kind={:?} video={:?} tiers={} cover={}",
                    item.story_id,
                    item.kind,
                    item.video.as_ref().map(|file| (
                        file.file_id,
                        file.size,
                        file.local_path.is_some()
                    )),
                    item.photo_tiers.len(),
                    item.photo.is_some()
                );
            }
        }
        // 资料页已经把用户名解析好了（user / supergroup 都在这份数据里）。
        if let Some(chat_id) = data.chat_id {
            self.story_store
                .set_username(chat_id, data.username.clone());
        }
        let poster = StoryPoster {
            chat_id: data.chat_id.unwrap_or(0),
            title: data.title.clone(),
            accent: data.accent,
            photo: data.photo.clone(),
            is_self: data.is_self(),
            is_bot: data.kind == ProfileKind::Bot,
            is_channel_or_group: matches!(data.kind, ProfileKind::Channel | ProfileKind::Group),
            username: data.username.clone().filter(|name| !name.is_empty()),
        };
        self.story_viewer.open(poster, items, index);
        self.mark_viewer_current_viewed();
    }

    /// 完整 story 回包到达时替换播放器里的同名占位条目。
    ///
    /// 播放器是打开那一刻的快照：从圆环点开时手里只有 storyInfo（没有封面 / 文案），
    /// 之后 getStory 回来必须换进当前列表，否则永远是空封面。
    pub(crate) fn refresh_viewer_story(&mut self, story: &serde_json::Value) {
        let Some(mut item) = crate::store::stories::StoryItem::from_json(story) else {
            return;
        };
        if !self.story_viewer.open {
            return;
        }
        let poster = self.story_viewer.poster.chat_id;
        if poster != 0 && item.poster_chat_id != 0 && item.poster_chat_id != poster {
            return;
        }
        let Some(slot_index) = self
            .story_viewer
            .items
            .iter()
            .position(|existing| existing.story_id == item.story_id)
        else {
            return;
        };
        // 占位条目没有内容；已经有内容的（资料页格子转来的）不被覆盖。
        let placeholder = {
            let slot = &self.story_viewer.items[slot_index];
            slot.kind == StoryKind::Unsupported && slot.photo.is_none()
        };
        if placeholder {
            let ids = item.area_chat_ids();
            let targets = self.story_area_targets(&ids);
            item.fill_area_targets(&targets);
            self.story_viewer.items[slot_index] = item;
        }
    }

    /// 标记播放器当前条目已看（圆环即时变灰）。
    fn mark_viewer_current_viewed(&mut self) {
        let Some(item) = self.story_viewer.current() else {
            return;
        };
        let chat_id = self.story_viewer.poster.chat_id;
        let story_id = item.story_id;
        if chat_id != 0 {
            self.story_store.mark_viewed(chat_id, story_id);
        }
    }

    /// 播放器动作分发。
    fn handle_story_action(
        &mut self,
        ctx: &egui::Context,
        action: crate::ui::overlays::story_viewer::Action,
    ) {
        use crate::ui::overlays::story_viewer::Action;
        match action {
            Action::Close => {
                self.story_viewer.close();
                self.stop_story_media();
            }
            Action::Viewed { chat_id, story_id } => {
                if std::env::var_os("TD_TRACE").is_some() {
                    eprintln!("[story] 查看条目 chat={chat_id} story={story_id}");
                }
                if chat_id != 0 {
                    self.story_store.mark_viewed(chat_id, story_id);
                }
            }
            Action::ToggleMute => self.story_viewer.muted = !self.story_viewer.muted,
            Action::CopyCaption(text) => {
                if text.is_empty() {
                    crate::ui::components::toast::info(crate::i18n::tr_owned(
                        "own.appdata.nothing_to_copy",
                    ));
                } else {
                    ctx.copy_text(text);
                    crate::ui::components::toast::success(crate::i18n::tr_owned(
                        "own.common.copied",
                    ));
                }
            }
            Action::CopyLink { story_id } => self.copy_story_link(story_id),
            Action::Delete(story_id) => self.delete_current_story(story_id),
            Action::SaveMedia { story_id } => self.save_story_media(story_id),
            Action::TogglePosted { story_id } => self.toggle_story_posted(story_id),
            Action::OpenLink { url } => {
                let url = url.trim().to_owned();
                if !url.is_empty() {
                    self.open_link(ctx, &url);
                }
            }
            Action::OpenArea {
                chat_id,
                message_id,
            } => {
                self.open_story_area(chat_id, message_id);
            }
            Action::OpenAreaLink { url } => {
                let url = url.trim().to_owned();
                if !url.is_empty() {
                    self.story_viewer.close();
                    self.stop_story_media();
                    self.open_link(ctx, &url);
                }
            }
            Action::Reply { story_id, text } => self.send_story_reply(story_id, text),
            Action::React { story_id, emoji } => self.set_story_reaction(story_id, emoji),
            Action::Share { story_id } => self.open_share_story_dialog(story_id),
            Action::ShareTo { chat_id, story_id } => self.share_story_to(chat_id, story_id),
            Action::Viewers { story_id } => self.request_story_viewers(story_id, false),
            Action::ViewersMore { story_id } => self.request_story_viewers(story_id, true),
            Action::CloseViewers => self.story_viewer.viewers = None,
            Action::CloseShare => self.story_viewer.share = None,
        }
    }

    /// 故事相关的请求回包（错误分支也一样）：返回 true 表示已消费。
    ///
    /// key 一律 `story_前缀:{poster_chat_id}:{story_id}`，与请求侧
    /// （见本文件的 *_request 函数）一一对应；分发在 app/updates.rs 的两处前缀拦截。
    pub(crate) fn handle_story_extra_response(&mut self, kind: &str, extra: &str, update: &Value) {
        if let Some(rest) = extra.strip_prefix("story_link:") {
            // getInternalLink(is_http = true) 正常回 httpUrl；个别链接类型回来的是
            // tg: 链接（internalLinkType*），先认 url，再认 link，都不行才报错。
            let link = update
                .get("url")
                .and_then(Value::as_str)
                .or_else(|| update.get("link").and_then(Value::as_str))
                .filter(|link| !link.is_empty());
            match link {
                Some(link) => {
                    // 剪贴板只能在 UI 上下文写：这里入队，下一帧统一 flush（同 msg_link）。
                    self.clipboard_pending.push(link.to_owned());
                    crate::ui::components::toast::success(crate::i18n::tr_owned(
                        "own.common.copied",
                    ));
                }
                None => {
                    eprintln!("[story] getInternalLink 回包没有链接（{rest} / {kind}）");
                    crate::ui::components::toast::error(crate::i18n::tr_owned(
                        "own.common.couldn_t_copy_the_link",
                    ));
                }
            }
            return;
        }
        if extra.starts_with("story_reply:") {
            if kind == "message" {
                // 发送成功：清空输入框（播放器不关，用户可以接着看下一条）。
                self.story_viewer.reply_text.clear();
                self.story_viewer.live_reply.clear();
                crate::ui::components::toast::success(crate::i18n::tr_owned("own.appdata.sent"));
            }
            return;
        }
        if extra.starts_with("story_reaction:") {
            if kind == "ok" {
                if let Some((chat_id, story_id)) = story_ids_from_extra(extra) {
                    self.story_store.finish_reaction(chat_id, story_id);
                }
            }
            return;
        }
        if extra.starts_with("story_share:") {
            if kind == "message" {
                self.story_viewer.share = None;
                crate::ui::components::toast::success(crate::i18n::tr_owned("own.appdata.shared"));
            }
            return;
        }
        if extra.starts_with("story_viewers:") {
            if kind == "storyInteractions" {
                self.apply_story_viewers(extra, update);
            }
            return;
        }
        if extra.starts_with("story_post_toggle:") {
            if kind == "ok" {
                self.on_story_post_toggle_ok(extra);
            }
            return;
        }
    }

    /// 故事请求失败：清加载态、回滚乐观反应、按动作 toast（V3）。
    pub(crate) fn handle_story_extra_error(&mut self, extra: &str, code: i64, message: &str) {
        eprintln!("[story] {extra} 失败：TDLib error {code}: {message}");
        if extra.starts_with("story_reaction:") {
            // 回滚到请求发出前的样子（不是再取反一次）。
            if let Some((chat_id, story_id)) = story_ids_from_extra(extra) {
                if self.story_store.fail_reaction(chat_id, story_id) {
                    self.sync_viewer_reaction(chat_id, story_id);
                }
            }
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_owned("own.appdata.couldn_t_set_the_reaction")
            ));
            return;
        }
        if extra.starts_with("story_viewers:") {
            if let Some(viewers) = self.story_viewer.viewers.as_mut() {
                viewers.loading = false;
            }
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_owned("own.appdata.couldn_t_load_viewers")
            ));
            return;
        }
        if extra.starts_with("story_link:") {
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_owned("own.common.couldn_t_copy_the_link")
            ));
            return;
        }
        if extra.starts_with("story_share:") {
            self.story_viewer.share = None;
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_owned("own.appdata.sharing_failed")
            ));
            return;
        }
        if extra.starts_with("story_reply:") {
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_owned("own.appdata.failed_to_reply")
            ));
            return;
        }
        if extra.starts_with("story_post_toggle:") {
            if let Some((chat_id, story_id)) = story_ids_from_extra(extra) {
                // 回滚发起时的乐观切换。
                let current = self
                    .story_viewer
                    .items
                    .iter()
                    .find(|item| item.story_id == story_id)
                    .map(|item| item.is_posted_to_chat_page)
                    .unwrap_or(false);
                self.set_viewer_item_posted(chat_id, story_id, !current);
            }
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_owned("own.story.action_failed")
            ));
            return;
        }
        if let Some(rest) = extra.strip_prefix("story_save:") {
            if let Ok(file_id) = rest.parse::<i32>() {
                self.story_save_pending.remove(&file_id);
            }
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_owned("own.common.save_failed")
            ));
        }
    }

    /// 故事发布者的公开用户名（「复制链接」入口的唯一数据判定，V1）。
    ///
    /// 私聊从 users 表（getUser / updateUser）取 editable_username；频道 / 群在本地
    /// 没有 supergroup 用户名缓存，只有资料页那份数据带 username，取不到就返回 None
    /// ——没有用户名就没有可分享的链接，菜单项因此不渲染。
    fn resolve_story_username(&self, chat_id: i64) -> Option<String> {
        if let Some(user_id) = self.chats.get(chat_id).and_then(|chat| chat.user_id) {
            if let Some(name) = self
                .users
                .get(&user_id)
                .and_then(|user| user.username.as_deref())
                .filter(|name| !name.is_empty())
            {
                return Some(name.to_owned());
            }
        }
        self.story_store.story_username(chat_id).map(str::to_owned)
    }

    /// 复制故事链接：getInternalLink(internalLinkTypeStory, is_http = true) 现算。
    ///
    /// 不本地拼 t.me 串：链接形状（https vs tg:）由 TDLib 决定。
    /// 用户名由数据层判定（resolve_story_username），拿不到时菜单项根本不出现；
    /// 这里再判一次（第二层防御，V1）：直达动作调用也拒绝并 toast。
    fn copy_story_link(&mut self, story_id: i32) {
        let chat_id = self.story_viewer.poster.chat_id;
        let Some(username) = self
            .story_viewer
            .poster
            .username
            .clone()
            .filter(|name| !name.is_empty())
        else {
            eprintln!("[story] 复制链接被拒绝：故事 {story_id} 没有公开用户名");
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_story_has_no_link_to_copy",
            ));
            return;
        };
        if self.mock {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.demo_data_works_offline",
            ));
            return;
        }
        self.queue.push(
            story_request_key("story_link", chat_id, story_id),
            Priority::High,
            td::get_internal_link(
                td::InternalLinkType::internalLinkTypeStory {
                    story_poster_username: username,
                    story_id,
                },
                true,
            ),
        );
    }

    /// 回复故事：sendMessage + inputMessageReplyToStory。
    ///
    /// TDLib 只允许在故事发布者自己的会话里回复（频道故事不能回复），所以发到
    /// poster_chat_id，而不是当前打开的会话。
    fn send_story_reply(&mut self, story_id: i32, text: String) {
        let chat_id = self.story_viewer.poster.chat_id;
        if text.trim().is_empty() {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.nothing_to_reply_with",
            ));
            return;
        }
        if chat_id == 0 {
            eprintln!("[story] 回复被拒绝：故事 {story_id} 没有发布者会话");
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.you_can_t_reply_to_this_story",
            ));
            return;
        }
        if self.mock {
            self.story_viewer.reply_text.clear();
            self.story_viewer.live_reply.clear();
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.demo_data_works_offline",
            ));
            return;
        }
        let content = td::InputMessageContent::inputMessageText {
            text: td::FormattedText::formattedText {
                text,
                entities: Vec::new(),
            },
            // 故事回复是纯文本对话，不要生成链接预览。
            link_preview_options: None,
            clear_draft: false,
        };
        self.queue.push(
            story_request_key("story_reply", chat_id, story_id),
            Priority::High,
            td::send_message(chat_id, content).reply_to(
                td::InputMessageReplyTo::inputMessageReplyToStory {
                    story_poster_chat_id: chat_id,
                    story_id,
                },
            ),
        );
    }

    /// 设置 / 取消反应：setStoryReaction，乐观改两份数据（播放器快照 + store）。
    fn set_story_reaction(&mut self, story_id: i32, emoji: Option<String>) {
        let chat_id = self.story_viewer.poster.chat_id;
        if chat_id == 0 {
            eprintln!("[story] 反应被拒绝：故事 {story_id} 没有发布者会话");
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.you_can_t_react_to_this_story",
            ));
            return;
        }
        // 先改 store（带在飞保护：连点第二下直接返回 None），再同步到播放器快照。
        if self
            .story_store
            .begin_reaction(chat_id, story_id, emoji.as_deref())
            .is_none()
        {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.submitting_the_previous_reaction",
            ));
            return;
        }
        self.sync_viewer_reaction(chat_id, story_id);
        if self.mock {
            // 示例数据：只做本地乐观效果（演示截图也能看到红心）。
            return;
        }
        // 取消反应 = reaction_type 传 null（typed setter 只接受 Some，因此干脆不调用它）。
        let request = td::set_story_reaction(chat_id, story_id, true);
        let request = match emoji {
            Some(emoji) => request.reaction_type(td::ReactionType::reactionTypeEmoji { emoji }),
            None => request,
        };
        self.queue.push(
            story_request_key("story_reaction", chat_id, story_id),
            Priority::High,
            request,
        );
    }

    /// 把 store 里的反应状态同步进播放器快照。
    ///
    /// 播放器打开时拿到的是快照，store 里是同一批条目：两边必须一起改，
    /// 否则关掉播放器再打开会看到旧的红心（只拷三个字段，不复制整个条目，H11）。
    fn sync_viewer_reaction(&mut self, chat_id: i64, story_id: i32) {
        let Some(item) = self
            .story_store
            .items(chat_id)
            .into_iter()
            .find(|item| item.story_id == story_id)
        else {
            return;
        };
        if let Some(slot) = self
            .story_viewer
            .items
            .iter_mut()
            .find(|slot| slot.story_id == story_id)
        {
            slot.liked = item.liked;
            slot.reaction_emoji = item.reaction_emoji;
            slot.reaction_count = item.reaction_count;
        }
    }

    /// 分享：打开「发送给…」会话选择器。
    ///
    /// 取舍：现有转发选择器（p0 ForwardDraft）以 message id 为单位，塞不进 story。
    /// 这里做单会话转发的最小可信实现，多选 / 评论待后续补。
    fn open_share_story_dialog(&mut self, story_id: i32) {
        let mut targets: Vec<crate::ui::overlays::story_viewer::ShareTarget> = Vec::new();
        for id in self.chats.ordered_ids() {
            let Some(chat) = self.chats.get(id) else {
                continue;
            };
            // 秘密聊天不能转发故事（TDLib：stories can't be forwarded to secret chats）。
            if chat.kind == ChatKind::Secret {
                continue;
            }
            targets.push(crate::ui::overlays::story_viewer::ShareTarget {
                chat_id: id,
                title: chat.title.clone(),
                accent: chat.accent,
                photo: chat.photo.clone(),
            });
        }
        if targets.is_empty() {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.no_chats_available",
            ));
            return;
        }
        self.story_viewer.share = Some(crate::ui::overlays::story_viewer::ShareState {
            story_id,
            query: String::new(),
            targets,
        });
    }

    /// 分享到指定会话：sendMessage + inputMessageStory。
    fn share_story_to(&mut self, chat_id: i64, story_id: i32) {
        let poster_chat_id = self.story_viewer.poster.chat_id;
        if poster_chat_id == 0 {
            eprintln!("[story] 分享被拒绝：故事 {story_id} 没有发布者会话");
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_story_can_t_be_shared",
            ));
            return;
        }
        if self.mock {
            self.story_viewer.share = None;
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.demo_data_works_offline",
            ));
            return;
        }
        self.queue.push(
            story_request_key("story_share", poster_chat_id, story_id),
            Priority::High,
            td::send_message(
                chat_id,
                td::InputMessageContent::inputMessageStory {
                    story_poster_chat_id: poster_chat_id,
                    story_id,
                },
            ),
        );
    }

    /// 拉观看者名单（第一页 / next_offset 翻页）。
    ///
    /// 免费用户看过期故事只能看到反应数、看不到名单：
    /// TDLib 侧暂拿不到这个标记，先留 ViewersState.limited 字段与兜底文案（H7）。
    fn request_story_viewers(&mut self, story_id: i32, more: bool) {
        let chat_id = self.story_viewer.poster.chat_id;
        let offset = if more {
            match self.story_viewer.viewers.as_ref() {
                Some(state) if !state.next_offset.is_empty() => state.next_offset.clone(),
                // 没有下一页 / 弹窗没开：不发请求（按钮本来也不该出现）。
                _ => return,
            }
        } else {
            String::new()
        };
        if self.mock {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.demo_data_works_offline",
            ));
            return;
        }
        let state = self.story_viewer.viewers.get_or_insert_with(|| {
            crate::ui::overlays::story_viewer::ViewersState {
                story_id,
                ..Default::default()
            }
        });
        state.story_id = story_id;
        state.loading = true;
        // 翻页的 key 末尾多一段 :more：回包据此判断「追加」还是「替换第一页」，
        // 不必猜当前播放器停在哪一条（用户可能在等回包时切条）。
        let mut key = story_request_key("story_viewers", chat_id, story_id);
        if more {
            key.push_str(":more");
        }
        self.queue.push(
            key,
            Priority::High,
            td::get_story_interactions(story_id, String::new(), false, false, false, offset, 20),
        );
    }

    /// getStoryInteractions 回包 → 观看者弹窗（名字 / 头像 / 时间从 store 取）。
    fn apply_story_viewers(&mut self, extra: &str, update: &Value) {
        let page = crate::store::stories::parse_story_interactions(update);
        let mut rows: Vec<crate::ui::overlays::story_viewer::ViewerRow> = Vec::new();
        for entry in &page.entries {
            let (name, accent, photo) = self.story_viewer_identity(entry);
            rows.push(crate::ui::overlays::story_viewer::ViewerRow {
                name,
                accent,
                photo,
                time: crate::store::stories::story_relative_time(entry.date),
                reaction: entry.reaction.clone(),
            });
        }
        let Some(state) = self.story_viewer.viewers.as_mut() else {
            return;
        };
        state.loading = false;
        state.total = page.total_count;
        state.next_offset = page.next_offset;
        // 翻页是追加，第一页是替换（TDLib 的 offset 已指向下一条）。
        if extra.contains(":more") {
            state.rows.extend(rows);
        } else {
            state.rows = rows;
        }
    }

    /// 互动条目 → 展示名 / 配色 / 头像（用户走 users 表，频道身份走 chats 表）。
    fn story_viewer_identity(
        &self,
        entry: &crate::store::stories::StoryViewerEntry,
    ) -> (String, u8, Option<crate::store::models::AvatarPhoto>) {
        if entry.user_id != 0 {
            if let Some(user) = self.users.get(&entry.user_id) {
                return (user.display(), user.accent, user.photo.clone());
            }
            return (crate::i18n::tr_owned("StarsTransactionUnknown"), 0, None);
        }
        if let Some(chat) = self.chats.get(entry.chat_id) {
            return (chat.title.clone(), chat.accent, chat.photo.clone());
        }
        (crate::i18n::tr_owned("own.appdata.unknown_chat"), 0, None)
    }

    /// 删除当前故事：先按 deleteStory 发请求，再从本地列表 / store 移除（乐观）。
    fn delete_current_story(&mut self, story_id: i32) {
        let chat_id = self.story_viewer.poster.chat_id;
        if !self.mock && chat_id != 0 {
            self.queue.push(
                format!("delete_story:{chat_id}:{story_id}"),
                Priority::High,
                td::delete_story(chat_id, story_id),
            );
        }
        self.story_viewer
            .items
            .retain(|item| item.story_id != story_id);
        if self.story_viewer.items.is_empty() {
            self.story_viewer.close();
        } else if self.story_viewer.index >= self.story_viewer.items.len() {
            self.story_viewer.index = self.story_viewer.items.len() - 1;
            self.story_viewer.progress = 0.0;
        }
        if chat_id != 0 {
            let mut items = self.story_store.items(chat_id);
            items.retain(|item| item.story_id != story_id);
            self.story_store.replace_items(chat_id, items);
        }
        crate::ui::components::toast::success(crate::i18n::tr_owned("own.common.deleted"));
    }

    /// 点击故事区域贴纸（消息链接）：关闭播放器并跳到目标会话的具体消息。
    pub(crate) fn open_story_area(&mut self, chat_id: i64, message_id: i64) {
        if chat_id == 0 {
            eprintln!("[story] 区域贴纸跳转被拒绝：目标会话为空");
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.story.target_unavailable",
            ));
            return;
        }
        eprintln!("[story] 点击区域贴纸：跳转会话 chat={chat_id} message={message_id}");
        self.story_viewer.close();
        self.stop_story_media();
        self.open_chat_jump_to_message(chat_id, message_id.max(0));
    }

    /// 「保存图片 / 保存视频」：已经落盘的直接复制到下载目录，否则先按 file_id 下载，
    /// 完成后由 `note_story_save_file` 落盘并提示。
    fn save_story_media(&mut self, story_id: i32) {
        let Some(item) = self.story_viewer.current().cloned() else {
            return;
        };
        let chat_id = self.story_viewer.poster.chat_id;
        let (file_id, local_path, suggested_name) = match item.kind {
            StoryKind::Photo => {
                let Some(photo) = item.photo_tiers.last().or(item.photo.as_ref()) else {
                    eprintln!("[story] 保存故事被拒绝：故事 {story_id} 没有图片文件");
                    crate::ui::components::toast::error(crate::i18n::tr_owned(
                        "own.common.save_failed",
                    ));
                    return;
                };
                (
                    photo.file_id,
                    photo.local_path.clone(),
                    format!("story_{chat_id}_{story_id}.jpg"),
                )
            }
            StoryKind::Video => {
                let Some(video) = item.video.as_ref() else {
                    eprintln!("[story] 保存故事被拒绝：故事 {story_id} 没有视频文件");
                    crate::ui::components::toast::error(crate::i18n::tr_owned(
                        "own.common.save_failed",
                    ));
                    return;
                };
                (
                    video.file_id,
                    video.local_path.clone(),
                    format!("story_{chat_id}_{story_id}.mp4"),
                )
            }
            _ => {
                eprintln!("[story] 保存故事被拒绝：故事 {story_id} 类型不支持保存");
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.common.save_failed",
                ));
                return;
            }
        };
        if self.mock {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.demo_data_works_offline",
            ));
            return;
        }
        if let Some(path) = local_path.filter(|path| path.is_file()) {
            self.save_story_local_file(&path, &suggested_name);
            return;
        }
        if file_id <= 0 {
            eprintln!("[story] 保存故事被拒绝：故事 {story_id} 没有可下载的文件");
            crate::ui::components::toast::error(crate::i18n::tr_owned("own.common.save_failed"));
            return;
        }
        self.story_save_pending.insert(file_id, suggested_name);
        let key = format!("story_save:{file_id}");
        if !self.queue.contains(&key) {
            let pushed = self.queue.push(
                key,
                Priority::High,
                td::download_file(file_id, 16, 0, 0, false),
            );
            if !pushed {
                self.story_save_pending.remove(&file_id);
                eprintln!("[story] 保存故事文件入队失败 file={file_id}");
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.common.save_failed",
                ));
                return;
            }
        }
        crate::ui::components::toast::info(crate::i18n::tr_owned("own.story.saving"));
    }

    /// `updateFile` / `file`：故事「保存到下载」的文件下载完成 → 落盘并提示。
    pub(crate) fn note_story_save_file(&mut self, file: &Value) {
        let file_id = file.get("id").and_then(Value::as_i64).unwrap_or(0) as i32;
        if file_id == 0 || !self.story_save_pending.contains_key(&file_id) {
            return;
        }
        if !crate::store::models::file_downloaded(file) {
            return;
        }
        let Some(path) = file
            .pointer("/local/path")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
        else {
            return;
        };
        let Some(name) = self.story_save_pending.remove(&file_id) else {
            return;
        };
        let path = std::path::PathBuf::from(path);
        self.save_story_local_file(&path, &name);
    }

    /// 把已落盘的故事文件复制到系统下载目录（Android 走系统另存为通道）。
    fn save_story_local_file(&mut self, source: &std::path::Path, name: &str) {
        if !source.is_file() {
            eprintln!(
                "[story] 保存故事文件失败：本地文件不存在 {}",
                source.display()
            );
            crate::ui::components::toast::error(crate::i18n::tr_owned("own.common.save_failed"));
            return;
        }
        #[cfg(target_os = "android")]
        {
            if let Err(error) = crate::app_lifecycle::save_to_android_downloads(source, name) {
                eprintln!(
                    "[story] 无法启动 Android 保存到下载：{error}（{}）",
                    source.display()
                );
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.common.save_failed",
                ));
            }
        }
        #[cfg(not(target_os = "android"))]
        match super::file_save::save_local_file_to_downloads(source, name) {
            Ok(target) => {
                let path = target.display().to_string();
                crate::ui::components::toast::success(crate::i18n::tr_fmt(
                    "own.overlays.saved_to",
                    &[path],
                ));
            }
            Err(error) => {
                eprintln!(
                    "[story] 保存故事到下载失败：{error}（{}）",
                    source.display()
                );
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.common.save_failed",
                ));
            }
        }
    }

    /// 「保存到主页 / 从主页移除」：toggleStoryIsPostedToChatPage（先乐观改状态）。
    fn toggle_story_posted(&mut self, story_id: i32) {
        let chat_id = self.story_viewer.poster.chat_id;
        if chat_id == 0 {
            eprintln!("[story] 切换主页发布被拒绝：故事 {story_id} 没有发布者会话");
            crate::ui::components::toast::error(crate::i18n::tr_owned("own.story.action_failed"));
            return;
        }
        let Some(current) = self.story_viewer.current() else {
            return;
        };
        let target = !current.is_posted_to_chat_page;
        if self.mock {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.demo_data_works_offline",
            ));
            return;
        }
        let key = story_request_key("story_post_toggle", chat_id, story_id);
        if !self.queue.contains(&key) {
            let pushed = self.queue.push(
                key,
                Priority::High,
                td::toggle_story_is_posted_to_chat_page(chat_id, story_id, target),
            );
            if !pushed {
                eprintln!("[story] 切换主页发布入队失败 story={story_id}");
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.story.action_failed",
                ));
                return;
            }
        }
        self.set_viewer_item_posted(chat_id, story_id, target);
    }

    fn set_viewer_item_posted(&mut self, chat_id: i64, story_id: i32, posted: bool) {
        if let Some(slot) = self
            .story_viewer
            .items
            .iter_mut()
            .find(|item| item.story_id == story_id)
        {
            slot.is_posted_to_chat_page = posted;
        }
        let mut items = self.story_store.items(chat_id);
        let mut changed = false;
        for item in &mut items {
            if item.story_id == story_id && item.is_posted_to_chat_page != posted {
                item.is_posted_to_chat_page = posted;
                changed = true;
            }
        }
        if changed {
            self.story_store.replace_items(chat_id, items);
        }
    }

    /// `toggleStoryIsPostedToChatPage` 回包 Ok：提示结果（状态已在发起时乐观写入）。
    pub(crate) fn on_story_post_toggle_ok(&mut self, extra: &str) {
        let Some((_, story_id)) = story_ids_from_extra(extra) else {
            return;
        };
        let posted = self
            .story_viewer
            .items
            .iter()
            .find(|item| item.story_id == story_id)
            .map(|item| item.is_posted_to_chat_page)
            .unwrap_or(false);
        let text = if posted {
            crate::i18n::tr_owned("SaveToPosts")
        } else {
            crate::i18n::tr_owned("RemoveFromPosts")
        };
        crate::ui::components::toast::success(text);
    }

    /// 每帧把故事状态发布成 UI 线程局部快照（标题栏叠加 / 列表横条 / 行头像环读它）。
    fn publish_story_snapshot(&mut self) {
        use crate::ui::components::story_ring::{StoryChip, StorySnapshot};
        let version = self.story_store.version();
        if version == self.story_snapshot_version {
            return;
        }
        self.story_snapshot_version = version;
        if self.story_store.is_empty() {
            crate::ui::components::story_ring::publish(StorySnapshot::default());
            return;
        }
        let ids = self.story_store.ordered_chat_ids();
        let mut chips: Vec<StoryChip> = Vec::with_capacity(ids.len());
        for id in ids {
            let Some(state) = self.story_store.state(id) else {
                continue;
            };
            let Some(entry) = self.story_store.chat(id) else {
                continue;
            };
            let mut title = entry.title.clone();
            let mut accent = entry.accent;
            let mut photo = entry.photo.clone();
            // 身份信息缺省时用会话表补齐（演示 / 真实链路首次出现都走这里）。
            if title.is_empty() {
                if let Some(chat) = self.chats.get(id) {
                    title = chat.title.clone();
                    accent = chat.accent;
                    photo = chat.photo.clone();
                }
            }
            chips.push(StoryChip {
                chat_id: id,
                title,
                accent,
                photo,
                state,
            });
        }
        let self_chip = self.story_store.self_chat_id().and_then(|id| {
            let state = self.story_store.state(id)?;
            let entry = self.story_store.chat(id)?;
            Some(StoryChip {
                chat_id: id,
                title: entry.title.clone(),
                accent: entry.accent,
                photo: entry.photo.clone(),
                state,
            })
        });
        // 会话列表行的圆环：全部有活跃故事的会话（不限动态列表）。
        let mut row_chips: Vec<StoryChip> = Vec::new();
        for id in self.story_store.all_chat_ids() {
            if chips.iter().any(|chip| chip.chat_id == id) {
                continue;
            }
            let Some(state) = self.story_store.state(id) else {
                continue;
            };
            let Some(entry) = self.story_store.chat(id) else {
                continue;
            };
            let mut title = entry.title.clone();
            let mut accent = entry.accent;
            let mut photo = entry.photo.clone();
            if title.is_empty() {
                if let Some(chat) = self.chats.get(id) {
                    title = chat.title.clone();
                    accent = chat.accent;
                    photo = chat.photo.clone();
                }
            }
            row_chips.push(StoryChip {
                chat_id: id,
                title,
                accent,
                photo,
                state,
            });
        }
        crate::ui::components::story_ring::publish(StorySnapshot {
            self_chip,
            chips,
            row_chips,
            max_rings: crate::ui::components::story_ring::MAX_STORY_RINGS,
        });
    }

    /// 每帧调用的故事播种：连接就绪后补齐「谁有活跃动态」。
    ///
    /// updateChatActiveStories 只在状态变化时推一次，客户端晚于首次同步连上
    /// （或者刚切完账户）就永远收不到那一批，列表 / 标题栏 / 横条因此全空。
    /// 具体做法：
    /// - 主列表 + 归档各拉一次（加载完固定返回 404，错误静默）；
    /// - 自己的私聊走 createPrivateChat，拿到 chat id 后按 chat_id 拉活跃动态；
    /// - 圆环重建（storyInfo 只有 id / date / is_live）后按 id 补齐完整 story，
    ///   getChatActiveStories 只给 storyInfo，不打 getStory 播放器就没有内容。
    pub(crate) fn story_bootstrap(&mut self) {
        if self.mock || !matches!(self.auth.state, crate::auth::AuthState::Ready) {
            return;
        }
        if !self.story_lists_requested {
            self.story_lists_requested = true;
            for (key, list) in [
                ("story_list_main", td::StoryList::storyListMain),
                ("story_list_archive", td::StoryList::storyListArchive),
            ] {
                self.queue
                    .push(key.to_owned(), Priority::Low, td::load_active_stories(list));
            }
        }
        // 自己的私聊：标题栏自己的圆环靠它。
        if !self.story_self_requested {
            if let Some(me) = self.self_user_id {
                self.story_self_requested = true;
                self.queue.push(
                    "story_self_chat".to_owned(),
                    Priority::Low,
                    td::create_private_chat(me, false),
                );
            }
        }
        self.request_missing_story_details();
        self.request_missing_message_stories();
    }

    /// 圆环已经画出来、但条目还只是 storyInfo 占位时补一次完整 story。
    ///
    /// 只补「播放器真的要用」的：占位条目（Unsupported 且无封面）才发请求，
    /// 已经拿到内容的条目跳过，避免每帧重复排队。
    fn request_missing_story_details(&mut self) {
        for chat_id in self.story_store.ordered_chat_ids() {
            let pending: Vec<i32> = self
                .story_store
                .items(chat_id)
                .into_iter()
                .filter(|item| item.kind == StoryKind::Unsupported && item.photo.is_none())
                .map(|item| item.story_id)
                .collect();
            for story_id in pending {
                self.queue.push(
                    format!("story_full:{chat_id}:{story_id}"),
                    Priority::Low,
                    td::get_story(chat_id, story_id, false),
                );
            }
        }
    }

    /// 当前消息窗口里的 `messageStory`：按 (poster_chat_id, story_id) 只发一次 getStory。
    ///
    /// 结果写进 `story_cards` 缓存，并把状态 / 内容回填到所有已加载的同名消息快照；
    /// 失败 / 过期同样落状态，下一帧不会再次排队。
    fn request_missing_message_stories(&mut self) {
        let mut missing: Vec<(i64, i32)> = Vec::new();
        let mut sync: Vec<(i64, i32)> = Vec::new();
        {
            let cached = &self.story_cards;
            let mut visit = |message: &MessageView| {
                let Some(story) = crate::store::message::story_message_of(&message.content) else {
                    return;
                };
                let key = (story.poster_chat_id, story.story_id);
                if cached.contains_key(&key) {
                    if story.state == StoryCardState::Idle && !sync.contains(&key) {
                        sync.push(key);
                    }
                } else if story.state == StoryCardState::Idle && !missing.contains(&key) {
                    missing.push(key);
                }
            };
            for message in &self.messages {
                visit(message);
            }
            for message in &self.pinned.messages {
                visit(message);
            }
            if let Some(latest) = self.pinned.latest.as_ref() {
                visit(latest);
            }
            if let Some(thread) = self.thread.as_ref() {
                visit(&thread.root);
                for comment in &thread.comments {
                    visit(comment);
                }
            }
        }
        for (poster_chat_id, story_id) in sync {
            self.apply_story_card_to_messages(poster_chat_id, story_id);
        }
        for (poster_chat_id, story_id) in missing {
            if poster_chat_id == 0 || story_id <= 0 {
                self.story_cards.insert(
                    (poster_chat_id, story_id),
                    StoryCardEntry {
                        state: StoryCardState::Failed,
                        item: None,
                    },
                );
                self.apply_story_card_to_messages(poster_chat_id, story_id);
                continue;
            }
            self.story_cards.insert(
                (poster_chat_id, story_id),
                StoryCardEntry {
                    state: StoryCardState::Loading,
                    item: None,
                },
            );
            let key = story_request_key("story_card", poster_chat_id, story_id);
            let pushed = self.queue.push(
                key.clone(),
                Priority::Normal,
                td::get_story(poster_chat_id, story_id, false),
            );
            if !pushed && !self.queue.contains(&key) {
                eprintln!(
                    "[story] 消息卡片 getStory 入队被拒 poster={poster_chat_id} story={story_id}"
                );
                self.story_cards.insert(
                    (poster_chat_id, story_id),
                    StoryCardEntry {
                        state: StoryCardState::Failed,
                        item: None,
                    },
                );
            }
            self.apply_story_card_to_messages(poster_chat_id, story_id);
        }
    }

    /// 把 `story_cards` 里的缓存结果回填到所有已加载的消息快照。
    fn apply_story_card_to_messages(&mut self, poster_chat_id: i64, story_id: i32) {
        // H11：缓存借用期间还要改消息列表；复制的是小结构（状态 + 封面句柄），
        // 避免为了绕开借用整份移动缓存。
        let Some(entry) = self.story_cards.get(&(poster_chat_id, story_id)).cloned() else {
            return;
        };
        let publisher = self.story_publisher_for_chat(poster_chat_id);
        let target_ids: Vec<i64> = entry
            .item
            .as_ref()
            .map(|item| item.area_chat_ids())
            .unwrap_or_default();
        let targets = self.story_area_targets(&target_ids);
        let apply = |message: &mut MessageView| {
            let crate::store::message::MessageContent::Media(media) = &mut message.content else {
                return;
            };
            let matches = media.story.as_ref().is_some_and(|story| {
                story.poster_chat_id == poster_chat_id && story.story_id == story_id
            });
            if !matches {
                return;
            }
            media.apply_story_card_entry(&entry);
            if let Some(story) = media.story.as_mut() {
                if let Some(publisher) = publisher.as_ref() {
                    story.publisher = publisher.clone();
                }
                if let Some(item) = story.item.as_mut() {
                    item.fill_area_targets(&targets);
                }
            }
        };
        for message in &mut self.messages {
            apply(message);
        }
        for message in &mut self.pinned.messages {
            apply(message);
        }
        if let Some(latest) = self.pinned.latest.as_mut() {
            apply(latest);
        }
        if let Some(thread) = self.thread.as_mut() {
            apply(&mut thread.root);
            for comment in &mut thread.comments {
                apply(comment);
            }
        }
        for message in self.profile_viewer_messages.values_mut() {
            apply(message);
        }
    }

    /// 故事发布者（poster_chat_id）的展示信息：优先 users 表（私聊），其次 chats 表。
    fn story_publisher_for_chat(
        &self,
        chat_id: i64,
    ) -> Option<crate::store::message::StoryPublisher> {
        let chat = self
            .chats
            .get(chat_id)
            .or_else(|| self.archived_chats.iter().find(|chat| chat.id == chat_id));
        if let Some(chat) = chat {
            if let Some(user) = chat.user_id.and_then(|user_id| self.users.get(&user_id)) {
                return Some(crate::store::message::StoryPublisher {
                    title: user.display(),
                    accent: user.accent,
                    photo: user.photo.clone(),
                    deleted: user.deleted,
                });
            }
            if !chat.title.trim().is_empty() || chat.photo.is_some() {
                return Some(crate::store::message::StoryPublisher {
                    title: chat.title.clone(),
                    accent: chat.accent,
                    photo: chat.photo.clone(),
                    deleted: false,
                });
            }
        }
        if let Some(user) = self.users.get(&chat_id) {
            return Some(crate::store::message::StoryPublisher {
                title: user.display(),
                accent: user.accent,
                photo: user.photo.clone(),
                deleted: user.deleted,
            });
        }
        None
    }

    /// `story_card:` 请求回包：解析完整 story，落缓存并回填消息卡片。
    pub(crate) fn on_story_card_response(&mut self, extra: &str, story: &Value) {
        let Some((chat_id, story_id)) = story_ids_from_extra(extra) else {
            eprintln!("[story] 消息卡片回包 extra 形状不对：{extra}");
            return;
        };
        let mut item = crate::store::stories::StoryItem::from_json(story);
        if let Some(item) = item.as_mut() {
            if item.poster_chat_id == 0 {
                item.poster_chat_id = chat_id;
            }
            if item.story_id == 0 {
                item.story_id = story_id;
            }
        }
        let expired = story
            .get("is_expired")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || item.as_ref().is_some_and(|item| item.is_expired);
        let entry = if expired {
            eprintln!("[story] 消息卡片故事已过期 poster={chat_id} story={story_id}");
            StoryCardEntry {
                state: StoryCardState::Expired,
                item: None,
            }
        } else if let Some(item) = item {
            if item.kind == StoryKind::Unsupported {
                eprintln!("[story] 消息卡片故事内容不可用 poster={chat_id} story={story_id}");
                StoryCardEntry {
                    state: StoryCardState::Failed,
                    item: None,
                }
            } else {
                StoryCardEntry {
                    state: StoryCardState::Ready,
                    item: Some(item),
                }
            }
        } else {
            eprintln!("[story] 消息卡片故事解析为空 poster={chat_id} story={story_id}");
            StoryCardEntry {
                state: StoryCardState::Failed,
                item: None,
            }
        };
        self.story_cards.insert((chat_id, story_id), entry);
        self.apply_story_card_to_messages(chat_id, story_id);
        // 发布者信息可能还没回填（新消息 + 回包同帧）：让下一帧元信息补全重跑一次。
        self.messages_meta_dirty = true;
    }

    /// `story_card:` 请求失败：过期 / 不可用落状态，不自动重试（避免每帧重复排队）。
    pub(crate) fn on_story_card_error(&mut self, extra: &str, code: i64, message: &str) {
        let Some((chat_id, story_id)) = story_ids_from_extra(extra) else {
            eprintln!("[story] 消息卡片错误 extra 形状不对：{extra}");
            return;
        };
        let lower = message.to_ascii_lowercase();
        let expired = code == 404
            || lower.contains("expired")
            || lower.contains("not found")
            || lower.contains("not_found");
        eprintln!(
            "[story] 消息卡片 getStory 失败 poster={chat_id} story={story_id} code={code}: {message}"
        );
        let state = if expired {
            StoryCardState::Expired
        } else {
            StoryCardState::Failed
        };
        self.story_cards
            .insert((chat_id, story_id), StoryCardEntry { state, item: None });
        self.apply_story_card_to_messages(chat_id, story_id);
    }

    /// `story_card:` 请求超时：收敛为 Failed，避免卡片永远停在加载骨架。
    pub(crate) fn on_story_card_timeout(&mut self, key: &str) {
        let Some((chat_id, story_id)) = story_ids_from_extra(key) else {
            return;
        };
        eprintln!("[story] 消息卡片 getStory 超时 {key}");
        self.story_cards.insert(
            (chat_id, story_id),
            StoryCardEntry {
                state: StoryCardState::Failed,
                item: None,
            },
        );
        self.apply_story_card_to_messages(chat_id, story_id);
    }

    /// 点击故事消息卡片：打开单条故事查看器并定位到该条。区域贴纸的跳转由卡片
    /// 命中区域后单独发事件，不在这里按整张卡片处理。
    pub(crate) fn open_story_from_message(
        &mut self,
        message_id: u64,
        poster_chat_id: i64,
        story_id: i32,
    ) {
        let key = (poster_chat_id, story_id);
        let state = self
            .story_cards
            .get(&key)
            .map(|entry| entry.state)
            .unwrap_or(StoryCardState::Idle);
        match state {
            StoryCardState::Idle => {
                self.story_cards.insert(
                    key,
                    StoryCardEntry {
                        state: StoryCardState::Loading,
                        item: None,
                    },
                );
                let queue_key = story_request_key("story_card", poster_chat_id, story_id);
                let pushed = self.queue.push(
                    queue_key.clone(),
                    Priority::High,
                    td::get_story(poster_chat_id, story_id, false),
                );
                if !pushed && !self.queue.contains(&queue_key) {
                    self.story_cards.insert(
                        key,
                        StoryCardEntry {
                            state: StoryCardState::Failed,
                            item: None,
                        },
                    );
                    self.apply_story_card_to_messages(poster_chat_id, story_id);
                    eprintln!(
                        "[story] 打开消息卡片失败：getStory 入队被拒 message={message_id} poster={poster_chat_id} story={story_id}"
                    );
                    crate::ui::components::toast::error(crate::i18n::tr_owned(
                        "own.message.story_unavailable",
                    ));
                    return;
                }
                self.apply_story_card_to_messages(poster_chat_id, story_id);
                eprintln!(
                    "[story] 点击消息卡片：故事加载中 message={message_id} poster={poster_chat_id} story={story_id}"
                );
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.message.story_loading",
                ));
                return;
            }
            StoryCardState::Loading => {
                eprintln!(
                    "[story] 点击消息卡片：故事加载中 message={message_id} poster={poster_chat_id} story={story_id}"
                );
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.message.story_loading",
                ));
                return;
            }
            StoryCardState::Expired => {
                eprintln!(
                    "[story] 打开消息卡片被拒绝：故事已过期 message={message_id} poster={poster_chat_id} story={story_id}"
                );
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.message.story_expired",
                ));
                return;
            }
            StoryCardState::Failed => {
                eprintln!(
                    "[story] 打开消息卡片被拒绝：故事不可用 message={message_id} poster={poster_chat_id} story={story_id}"
                );
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.message.story_unavailable",
                ));
                return;
            }
            StoryCardState::Ready => {}
        }
        let Some(item) = self
            .story_cards
            .get(&key)
            .and_then(|entry| entry.item.clone())
        else {
            eprintln!(
                "[story] 打开消息卡片被拒绝：缺少完整故事 message={message_id} poster={poster_chat_id} story={story_id}"
            );
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.message.story_unavailable",
            ));
            return;
        };
        let fallback = self.story_publisher_for_chat(poster_chat_id);
        let chat_id = item.poster_chat_id;
        let poster = self.story_poster_for(chat_id, fallback.as_ref());
        let mut viewer_item = item.clone();
        self.story_store.apply_story_item(item);
        // 只把触发卡片的这一条交给播放器：不按会话取整份 story_store，
        // 也不补拉 / 同步同发布者的其它故事，避免出现左右切条。
        let area_ids = viewer_item.area_chat_ids();
        let area_targets = self.story_area_targets(&area_ids);
        viewer_item.fill_area_targets(&area_targets);
        self.story_viewer.open(poster, vec![viewer_item], 0);
        self.mark_viewer_current_viewed();
        if !self.story_viewer.open {
            eprintln!(
                "[story] 打开消息卡片失败：播放器未打开 message={message_id} poster={poster_chat_id} story={story_id}"
            );
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.message.story_unavailable",
            ));
        }
    }

    /// 调试钩子（只读一次环境变量，仅调试用）：
    /// - TD_STORY_VIEWER=1|self → 启动即打开自己的故事；=chat:<id>|<id> → 打开指定会话；
    /// - TD_STORY_STRIP=1 → 启动即展开「更多动态」横条；
    /// - TD_STORY_UNREAD=1 → 把演示会话都标成未读（截图对比绿环/灰环）。
    fn story_debug_hooks(&mut self) {
        if self.story_debug_done {
            return;
        }
        self.story_debug_done = true;
        if std::env::var("TD_STORY_STRIP").is_ok_and(|value| value == "1") {
            crate::ui::components::story_ring::set_stories_expanded(true);
        }
        if std::env::var("TD_STORY_UNREAD").is_ok_and(|value| value == "1") {
            // 截图对比绿环（未读）/ 灰环（已读）：把演示会话全部标成未读。
            let ids = self.story_store.ordered_chat_ids();
            for id in ids {
                self.story_store.set_unread(id, true);
            }
        }
        let Ok(value) = std::env::var("TD_STORY_VIEWER") else {
            return;
        };
        let chat_id = match value.as_str() {
            // 没有解析到自己的私聊时退回排序第一个动态会话，保证截图钩子可用。
            "" | "1" | "self" => self
                .story_store
                .self_chat_id()
                .or_else(|| self.story_store.ordered_chat_ids().first().copied()),
            other => {
                let raw = other.strip_prefix("chat:").unwrap_or(other);
                raw.parse::<i64>().ok()
            }
        };
        if let Some(chat_id) = chat_id {
            self.open_stories_for_chat(chat_id);
        }
    }
}

/// 故事请求的 @extra key：`前缀:{poster_chat_id}:{story_id}`。
///
/// 前缀决定 updates.rs 里的分发（story_link / story_reply / story_reaction /
/// story_share / story_viewers），后两段让回包自己带回要回滚 / 更新的目标，
/// 不必再猜「当前播放器停在哪一条」（用户可能在回包到达前切条）。
fn story_request_key(prefix: &str, chat_id: i64, story_id: i32) -> String {
    format!("{prefix}:{chat_id}:{story_id}")
}

/// 从 @extra 反解 (poster_chat_id, story_id)；形状不对返回 None。
///
/// 段数不对（多段 / 少段）一律不猜：宁可放弃回滚，也不要把别人的故事改掉。
fn story_ids_from_extra(extra: &str) -> Option<(i64, i32)> {
    let mut parts = extra.split(':');
    let _prefix = parts.next()?;
    let chat_id = parts.next()?.parse::<i64>().ok()?;
    let story_id = parts.next()?.parse::<i32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((chat_id, story_id))
}
