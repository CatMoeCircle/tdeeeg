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
use crate::store::stories::{StoryItem, StoryKind};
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
        if !self.story_viewer.advance() {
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
                            local_path: Some(path.clone()),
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
        let items = self.story_store.items(chat_id);
        if items.is_empty() {
            crate::ui::components::toast::info(crate::i18n::tr_own("该会话暂无动态"));
            return;
        }
        let (title, accent, photo, is_bot, is_group) = match self.chats.get(chat_id) {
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
        self.story_viewer.open(poster, items, 0);
        self.mark_viewer_current_viewed();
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
            crate::ui::components::toast::info(crate::i18n::tr_own("该资料暂无动态"));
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
        let Some(item) = crate::store::stories::StoryItem::from_json(story) else {
            return;
        };
        if !self.story_viewer.open {
            return;
        }
        let poster = self.story_viewer.poster.chat_id;
        if poster != 0 && item.poster_chat_id != 0 && item.poster_chat_id != poster {
            return;
        }
        let Some(slot) = self
            .story_viewer
            .items
            .iter_mut()
            .find(|existing| existing.story_id == item.story_id)
        else {
            return;
        };
        // 占位条目没有内容；已经有内容的（资料页格子转来的）不被覆盖。
        if slot.kind == StoryKind::Unsupported && slot.photo.is_none() {
            *slot = item;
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
                if chat_id != 0 {
                    self.story_store.mark_viewed(chat_id, story_id);
                }
            }
            Action::ToggleMute => self.story_viewer.muted = !self.story_viewer.muted,
            Action::CopyCaption(text) => {
                if text.is_empty() {
                    crate::ui::components::toast::info(crate::i18n::tr_own("没有可复制的文案"));
                } else {
                    ctx.copy_text(text);
                    crate::ui::components::toast::success(crate::i18n::tr_own("已复制"));
                }
            }
            Action::CopyLink { story_id } => self.copy_story_link(story_id),
            Action::Delete(story_id) => self.delete_current_story(story_id),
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
                    crate::ui::components::toast::success(crate::i18n::tr_own("已复制"));
                }
                None => {
                    eprintln!("[story] getInternalLink 回包没有链接（{rest} / {kind}）");
                    crate::ui::components::toast::error(crate::i18n::tr_own("复制链接失败"));
                }
            }
            return;
        }
        if extra.starts_with("story_reply:") {
            if kind == "message" {
                // 发送成功：清空输入框（播放器不关，用户可以接着看下一条）。
                self.story_viewer.reply_text.clear();
                self.story_viewer.live_reply.clear();
                crate::ui::components::toast::success(crate::i18n::tr_own("已发送"));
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
                crate::ui::components::toast::success(crate::i18n::tr_own("已分享"));
            }
            return;
        }
        if extra.starts_with("story_viewers:") {
            if kind == "storyInteractions" {
                self.apply_story_viewers(extra, update);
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
                crate::i18n::tr_own("设置反应失败")
            ));
            return;
        }
        if extra.starts_with("story_viewers:") {
            if let Some(viewers) = self.story_viewer.viewers.as_mut() {
                viewers.loading = false;
            }
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_own("加载观看者失败")
            ));
            return;
        }
        if extra.starts_with("story_link:") {
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_own("复制链接失败")
            ));
            return;
        }
        if extra.starts_with("story_share:") {
            self.story_viewer.share = None;
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_own("分享失败")
            ));
            return;
        }
        if extra.starts_with("story_reply:") {
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_own("回复失败")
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
            crate::ui::components::toast::error(crate::i18n::tr_own("这个故事没有可复制的链接"));
            return;
        };
        if self.mock {
            crate::ui::components::toast::info(crate::i18n::tr_own("示例数据不联网"));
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
            crate::ui::components::toast::info(crate::i18n::tr_own("没有可回复的内容"));
            return;
        }
        if chat_id == 0 {
            eprintln!("[story] 回复被拒绝：故事 {story_id} 没有发布者会话");
            crate::ui::components::toast::error(crate::i18n::tr_own("这个故事无法回复"));
            return;
        }
        if self.mock {
            self.story_viewer.reply_text.clear();
            self.story_viewer.live_reply.clear();
            crate::ui::components::toast::info(crate::i18n::tr_own("示例数据不联网"));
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
            crate::ui::components::toast::error(crate::i18n::tr_own("这个故事无法反应"));
            return;
        }
        // 先改 store（带在飞保护：连点第二下直接返回 None），再同步到播放器快照。
        if self
            .story_store
            .begin_reaction(chat_id, story_id, emoji.as_deref())
            .is_none()
        {
            crate::ui::components::toast::info(crate::i18n::tr_own("正在提交上一次反应"));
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
            crate::ui::components::toast::info(crate::i18n::tr_own("没有可用会话"));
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
            crate::ui::components::toast::error(crate::i18n::tr_own("这个故事无法分享"));
            return;
        }
        if self.mock {
            self.story_viewer.share = None;
            crate::ui::components::toast::info(crate::i18n::tr_own("示例数据不联网"));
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
            crate::ui::components::toast::info(crate::i18n::tr_own("示例数据不联网"));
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
            return (crate::i18n::tr_own("未知用户"), 0, None);
        }
        if let Some(chat) = self.chats.get(entry.chat_id) {
            return (chat.title.clone(), chat.accent, chat.photo.clone());
        }
        (crate::i18n::tr_own("未知会话"), 0, None)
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
        crate::ui::components::toast::success(crate::i18n::tr_own("已删除"));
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

#[cfg(test)]
mod reaction_request_tests {
    use super::*;
    use crate::tdlib::api::TdRequest;

    /// 复制链接：getInternalLink 的 @type + 两个字段都要对（key 里带 poster chat id）。
    #[test]
    fn internal_link_request_has_story_type_and_key() {
        let request = TdRequest::from(td::get_internal_link(
            td::InternalLinkType::internalLinkTypeStory {
                story_poster_username: "nick".to_owned(),
                story_id: 12,
            },
            true,
        ))
        .with_extra(&story_request_key("story_link", 99, 12));
        let value = request.value();
        assert_eq!(value["@type"], json!("getInternalLink"));
        assert_eq!(value["is_http"], json!(true));
        assert_eq!(value["type"]["@type"], json!("internalLinkTypeStory"));
        assert_eq!(value["type"]["story_poster_username"], json!("nick"));
        assert_eq!(value["type"]["story_id"], json!(12));
        assert_eq!(value["@extra"], json!("story_link:99:12"));
    }

    /// 回复故事：sendMessage + inputMessageReplyToStory，reply_to 结构必须精确。
    #[test]
    fn reply_request_carries_story_reply_to() {
        let content = td::InputMessageContent::inputMessageText {
            text: td::FormattedText::formattedText {
                text: "好看".to_owned(),
                entities: Vec::new(),
            },
            link_preview_options: None,
            clear_draft: false,
        };
        let request = TdRequest::from(td::send_message(77, content).reply_to(
            td::InputMessageReplyTo::inputMessageReplyToStory {
                story_poster_chat_id: 77,
                story_id: 12,
            },
        ));
        let value = request.value();
        assert_eq!(value["@type"], json!("sendMessage"));
        assert_eq!(value["chat_id"], json!(77));
        assert_eq!(
            value["reply_to"]["@type"],
            json!("inputMessageReplyToStory")
        );
        assert_eq!(value["reply_to"]["story_poster_chat_id"], json!(77));
        assert_eq!(value["reply_to"]["story_id"], json!(12));
        assert_eq!(
            value["input_message_content"]["@type"],
            json!("inputMessageText")
        );
        assert_eq!(
            value["input_message_content"]["text"]["text"],
            json!("好看")
        );
        // 链接预览显式关闭：字段存在即代表「不生成预览」，所以必须缺席。
        assert!(value["input_message_content"]
            .get("link_preview_options")
            .is_none());
    }

    /// 反应：设置时带 reaction_typeEmoji，取消时不带（reaction_type = null）。
    #[test]
    fn reaction_request_sets_and_clears_the_emoji() {
        let key = story_request_key("story_reaction", 5, 3);
        let set = TdRequest::from(td::set_story_reaction(5, 3, true).reaction_type(
            td::ReactionType::reactionTypeEmoji {
                emoji: "❤".to_owned(),
            },
        ))
        .with_extra(&key);
        let value = set.value();
        assert_eq!(value["@type"], json!("setStoryReaction"));
        assert_eq!(value["story_poster_chat_id"], json!(5));
        assert_eq!(value["story_id"], json!(3));
        assert_eq!(value["update_recent_reactions"], json!(true));
        assert_eq!(value["reaction_type"]["@type"], json!("reactionTypeEmoji"));
        assert_eq!(value["reaction_type"]["emoji"], json!("❤"));
        assert_eq!(value["@extra"], json!("story_reaction:5:3"));
        // 取消：不调用 reaction_type setter，字段缺席 = TDLib 侧 null = 撤销反应。
        let clear = TdRequest::from(td::set_story_reaction(5, 3, true));
        assert!(clear.value().get("reaction_type").is_none());
    }

    /// 分享：inputMessageStory 要带发布者会话与故事 id。
    #[test]
    fn share_request_sends_story_content() {
        let request = TdRequest::from(td::send_message(
            42,
            td::InputMessageContent::inputMessageStory {
                story_poster_chat_id: 5,
                story_id: 3,
            },
        ))
        .with_extra(&story_request_key("story_share", 5, 3));
        let value = request.value();
        assert_eq!(value["@type"], json!("sendMessage"));
        assert_eq!(value["chat_id"], json!(42));
        assert_eq!(
            value["input_message_content"]["@type"],
            json!("inputMessageStory")
        );
        assert_eq!(
            value["input_message_content"]["story_poster_chat_id"],
            json!(5)
        );
        assert_eq!(value["input_message_content"]["story_id"], json!(3));
    }

    /// 观看者：getStoryInteractions 的参数顺序与分页游标。
    #[test]
    fn viewers_request_pages_by_offset() {
        let request = TdRequest::from(td::get_story_interactions(
            3,
            String::new(),
            false,
            false,
            false,
            "next".to_owned(),
            20,
        ))
        .with_extra(&story_request_key("story_viewers", 5, 3));
        let value = request.value();
        assert_eq!(value["@type"], json!("getStoryInteractions"));
        assert_eq!(value["story_id"], json!(3));
        assert_eq!(value["offset"], json!("next"));
        assert_eq!(value["limit"], json!(20));
    }

    /// key 反解：正常形状能取回目标，多段 / 非数字一律拒绝（不猜）。
    #[test]
    fn key_round_trips_and_rejects_odd_shapes() {
        assert_eq!(
            story_ids_from_extra(&story_request_key("story_reaction", 5, 3)),
            Some((5, 3))
        );
        assert_eq!(story_ids_from_extra("story_reaction:5"), None);
        assert_eq!(story_ids_from_extra("story_reaction:5:3:9"), None);
        assert_eq!(story_ids_from_extra("story_reaction:x:3"), None);
        assert_eq!(story_ids_from_extra(""), None);
    }
}
