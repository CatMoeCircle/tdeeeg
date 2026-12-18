//! 故事（Stories）数据模型与本地状态。
//!
//! - 每个会话维护一组活跃故事，圆环只需要「未读 / 直播 / 数量」；
//! - 播放器消费完整的 [StoryItem]（内容类型 / 封面 / 文案 / 时长 / 互动信息）；
//! - 用户 id → chat id 的反查（资料页按用户画环）。
//!
//! 数据来源分两路：
//! - 真实链路：updateChatActiveStories（storyInfo，只有 id/date/is_live）与
//!   getChatActiveStories / getStory（完整 story）。入站响应分发在 app/updates.rs，
//!   解析函数已备好，等待 UI 接线。
//! - 示例数据构建：demo() 写入固定会话，聊天列表环 / 标题栏叠加 / 故事横条 /
//!   播放器全部由它驱动，可离线验收。
//!
//! 这里的类型不依赖 egui，UI 层只读；写入统一走本模块方法以维护 version。

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::Value;

use crate::store::models::{int_field, AvatarPhoto};

/// 故事内容类型（TDLib `storyContentPhoto` / `storyContentVideo` / `storyContentLive`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StoryKind {
    /// 照片故事：storyContentPhoto
    Photo,
    /// 视频故事：storyContentVideo（含静音动画视频）
    Video,
    /// 直播故事：storyContentLive
    Live,
    /// 不支持的内容（getStory 失败 / 未知类型）
    #[default]
    Unsupported,
}

impl StoryKind {
    /// 从故事 content 对象解析类型。
    pub fn from_content(content: &Value) -> Self {
        match content.get("@type").and_then(Value::as_str) {
            Some("storyContentPhoto") => Self::Photo,
            Some("storyContentVideo") => Self::Video,
            Some("storyContentLive") => Self::Live,
            _ => Self::Unsupported,
        }
    }
}

/// 播放器需要的原始媒体文件（TDLib `file` 精简）。
///
/// 视频故事走 `MediaSession::tdlib` 的 TDLib 流式播放：只要 `file_id` + `size`，
/// 由 `tdlib::file_stream` 按窗口下载并交给 GStreamer，不用等整文件落盘。
/// 照片故事用同一份信息做「分档渐进」：先要小档，命中后再升级到大档。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoryMediaFile {
    pub file_id: i32,
    /// 总字节数（`file.size`；未下完时用 `expected_size` 兜底）
    pub size: u64,
    pub width: i32,
    pub height: i32,
    /// 已经下载完成的本地路径（`local.path` + `is_downloading_completed`）：
    /// 命中时直接本地播放，不用再建 Range 流。
    pub local_path: Option<PathBuf>,
}

impl StoryMediaFile {
    /// 从 TDLib `file` 对象解析（宽高由调用方从父对象补）。
    pub fn from_json(file: &Value) -> Option<Self> {
        let file_id = int_field(file, "id").unwrap_or(0) as i32;
        if file_id <= 0 {
            return None;
        }
        let size = int_field(file, "size")
            .or_else(|| int_field(file, "expected_size"))
            .unwrap_or(0)
            .max(0) as u64;
        let local_path = file
            .pointer("/local/path")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
            .filter(|_| {
                file.pointer("/local/is_downloading_completed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            })
            .map(PathBuf::from);
        Some(Self {
            file_id,
            size,
            width: 0,
            height: 0,
            local_path,
        })
    }
}

/// 一条完整故事（播放器条目）。
#[derive(Debug, Clone, Default)]
pub struct StoryItem {
    /// TDLib story.id
    pub story_id: i32,
    /// 发布者会话 id（story.poster_chat_id）
    pub poster_chat_id: i64,
    /// 发布时间（Unix 秒）
    pub date: i64,
    pub kind: StoryKind,
    /// 文案（caption.text；空串 = 不画底部文案层）
    pub caption: String,
    /// 内容封面：照片取最大尺寸；视频取缩略图（复用头像下载/解码管线）
    pub photo: Option<AvatarPhoto>,
    /// 照片故事的全部尺寸档（小→大）：播放器先画已落盘的最大一档，再逐档升级。
    pub photo_tiers: Vec<AvatarPhoto>,
    /// 视频故事的原始文件（TDLib 流式播放用；照片 / 直播为空）
    pub video: Option<StoryMediaFile>,
    /// 视频是否无声动画（不显示静音按钮）
    pub animation: bool,
    /// 视频时长（秒；照片为 0）
    pub duration: f32,
    /// 是否可回复
    pub can_be_replied: bool,
    /// 是否可删除
    pub can_be_deleted: bool,
    /// 自己是否点过爱心（chosen_reaction_type 非空）
    pub liked: bool,
    /// 自己选中的反应 emoji（chosen_reaction_type 是 reactionEmoji 时的 emoji 文本）。
    ///
    /// 只存 emoji 而不存整个 ReactionType：爱心按钮只要知道「现在点的是哪个」，
    /// 再点同一个就是取消、点别的就是切换。
    pub reaction_emoji: Option<String>,
    /// 观看数（interaction_info.view_count）
    pub view_count: i32,
    /// 反应数（interaction_info.reaction_count）
    pub reaction_count: i32,
    /// 演示占位色：主题内置头像渐变下标 0..7（真实链路没有像素时也画它垫底）
    pub gradient: u8,
}

/// 照片故事的全部尺寸档（小→大、按 file_id 去重）。
///
/// TDLib 的 `photo.sizes` 里混着 `photoSize` / `photoSizeProgressive`：只有带
/// `photo` 文件对象的档位能下载（款过滤），其余跳过。
pub(crate) fn story_photo_tiers(photo: &Value) -> Vec<AvatarPhoto> {
    let mini = photo.pointer("/minithumbnail/data").and_then(Value::as_str);
    let mut tiers: Vec<(i64, AvatarPhoto)> = photo
        .get("sizes")
        .and_then(Value::as_array)
        .map(|sizes| {
            sizes
                .iter()
                .filter_map(|size| {
                    let file = size.get("photo")?;
                    let side = size
                        .get("width")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                        .max(size.get("height").and_then(Value::as_i64).unwrap_or(0));
                    let tier = AvatarPhoto::from_file(file, mini)?;
                    if tier.file_id <= 0 {
                        return None;
                    }
                    Some((side, tier))
                })
                .collect()
        })
        .unwrap_or_default();
    tiers.sort_by_key(|(side, _)| *side);
    tiers.dedup_by_key(|(_, tier)| tier.file_id);
    tiers.into_iter().map(|(_, tier)| tier).collect()
}

impl StoryItem {
    /// 从 TDLib story JSON 解析（getStory 的返回值 / update 里的完整对象）。
    pub fn from_json(value: &Value) -> Option<Self> {
        let story_id = int_field(value, "id")
            .or_else(|| int_field(value, "story_id"))
            .unwrap_or(0) as i32;
        if story_id == 0 {
            return None;
        }
        let Some(content) = value.get("content") else {
            return None;
        };
        let kind = StoryKind::from_content(content);
        let mut photo_tiers: Vec<AvatarPhoto> = Vec::new();
        let mut video_file: Option<StoryMediaFile> = None;
        let mut animation = false;
        let (photo, duration) = match kind {
            StoryKind::Photo => {
                if let Some(photo_json) = content.get("photo") {
                    photo_tiers = story_photo_tiers(photo_json);
                }
                let photo = content
                    .get("photo")
                    .and_then(|photo| AvatarPhoto::from_json(photo, 720));
                (photo, 0.0)
            }
            StoryKind::Video => {
                let raw = content.get("video");
                let photo = raw.and_then(|video| {
                    let file = video.pointer("/thumbnail/file")?;
                    let mini = video.pointer("/minithumbnail/data").and_then(Value::as_str);
                    AvatarPhoto::from_file(file, mini)
                });
                // 视频本体：流式播放只认 file_id + size（不要求本地已下载）。
                video_file = raw.and_then(|video| {
                    let mut media = StoryMediaFile::from_json(video.get("video")?)?;
                    media.width = int_field(video, "width").unwrap_or(0) as i32;
                    media.height = int_field(video, "height").unwrap_or(0) as i32;
                    Some(media)
                });
                animation = raw
                    .and_then(|video| video.get("is_animation"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let duration = raw
                    .and_then(|video| video.get("duration"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32;
                (photo, duration)
            }
            StoryKind::Live | StoryKind::Unsupported => (None, 0.0),
        };
        let caption = value
            .pointer("/caption/text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        // 自己选中的反应：liked 与 emoji 必须同源解析，否则会出现「红心亮着却
        // 不知道点的是哪个 emoji」，再点一次取消不掉。
        let chosen_reaction = chosen_reaction_emoji(value);
        Some(Self {
            story_id,
            poster_chat_id: int_field(value, "poster_chat_id").unwrap_or(0),
            date: int_field(value, "date").unwrap_or(0),
            kind,
            caption,
            photo,
            photo_tiers,
            video: video_file,
            animation,
            duration,
            can_be_replied: value
                .get("can_be_replied")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            can_be_deleted: value
                .get("can_be_deleted")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            liked: chosen_reaction.is_some(),
            reaction_emoji: chosen_reaction,
            view_count: int_field_at(value, "/interaction_info/view_count") as i32,
            reaction_count: int_field_at(value, "/interaction_info/reaction_count") as i32,
            gradient: story_id.rem_euclid(7) as u8,
        })
    }

    /// 资料页「故事」tab 的一个格子 → 播放器条目。
    ///
    /// 资料页网格的缩略图与播放器共用一份内容，打开播放器时直接把格子转成条目，
    /// 避免再要一次 getStory。
    pub fn from_profile_tile(tile: &crate::store::profile::StoryTile) -> Self {
        Self {
            story_id: tile.story_id,
            poster_chat_id: 0,
            date: tile.date,
            kind: tile.kind,
            caption: tile.caption.clone(),
            photo: tile.photo.clone(),
            photo_tiers: tile.photo_tiers.clone(),
            video: tile.video.clone(),
            animation: tile.animation,
            duration: tile.duration as f32,
            can_be_replied: true,
            can_be_deleted: false,
            liked: false,
            reaction_emoji: None,
            view_count: 0,
            reaction_count: 0,
            gradient: tile.gradient,
        }
    }
}

/// 圆环需要的会话级状态。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StoryChatState {
    /// 有未看过的故事（看完全部后变 false，圆环变灰）
    pub unread: bool,
    /// 该会话有一条故事正在直播（圆环整圈红色）
    pub live: bool,
    /// 活跃故事总条数：圆环按它分段。
    pub total: u8,
    /// 其中未看的条数：最新的这几段（收在 12 点前）走未读渐变，其余段走已读灰
    pub unread_count: u8,
}

/// 某个会话的全部活跃故事。
#[derive(Debug, Clone, Default)]
pub struct ChatStories {
    pub chat_id: i64,
    /// 展示名（标题栏叠加 / 横条文字；由 App 用会话表补齐）
    pub title: String,
    /// 头像渐变下标
    pub accent: u8,
    /// 头像照片（标题栏叠加 / 横条头像）
    pub photo: Option<AvatarPhoto>,
    /// 服务端标记：有未读故事
    pub unread: bool,
    /// 有直播故事
    pub live: bool,
    /// 排序权重（chatActiveStories.order，越大越靠前）
    pub order: i64,
    /// 是否属于动态列表（主/归档）。个人资料页按需拉到的公开故事 order=0，
    /// 不能进标题栏（不在会话活跃故事列表里）。
    pub in_story_list: bool,
    /// 服务端已读到哪一条（chatActiveStories.max_read_story_id）：
    /// 圆环分段时用 story_id 与它比大小来判定每段是否未读。
    pub max_read_story_id: i64,
    /// 发布者公开用户名（不含 @）：getInternalLink 现算故事链接的唯一输入。
    ///
    /// 拿不到（私聊 / 没设用户名 / 频道未拉 supergroup）时保持 None，
    /// 播放器据此**不显示**「复制链接」——没有用户名就没有可分享的链接。
    pub username: Option<String>,
    pub items: Vec<StoryItem>,
}

/// 故事全局状态（App 持有）。
#[derive(Debug, Default)]
pub struct StoryStore {
    entries: HashMap<i64, ChatStories>,
    /// 本地已查看的 story id（逐条打开播放器时记录，全部看完圆环立即变灰）
    viewed: HashMap<i64, Vec<i32>>,
    /// 自己的私聊 chat id（标题栏自己的圆环 / 排序最前）
    self_chat: Option<i64>,
    /// 数据版本：UI 快照只在变化时重建。
    version: u64,
    /// 在飞的反应请求：(chat_id, story_id) → 改动前的快照 + 改动前的 emoji。
    ///
    /// 回滚必须还原成「请求发出前的样子」，不能对当前值再取反：请求在飞期间
    /// 可能夹着服务端 updateStory，取反会把人家的反应算到自己头上。
    pending_reactions: HashMap<(i64, i32), (ReactionSnapshot, Option<String>)>,
}

impl StoryStore {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    fn touch(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    /// 乐观应用一次反应改动并记下回滚点（发请求前调用）。
    ///
    /// 同一 (chat, story) 已有在飞请求时直接返回 None：连点两下会让
    /// 「先发出去的失败回滚」把后一次结果抹掉（等回包再放开）。
    pub fn begin_reaction(
        &mut self,
        chat_id: i64,
        story_id: i32,
        target: Option<&str>,
    ) -> Option<ReactionSnapshot> {
        if self.pending_reactions.contains_key(&(chat_id, story_id)) {
            return None;
        }
        let previous_emoji = self
            .entries
            .get(&chat_id)
            .and_then(|entry| entry.items.iter().find(|item| item.story_id == story_id))
            .and_then(|item| item.reaction_emoji.clone());
        let snapshot = self.set_reaction(chat_id, story_id, target)?;
        self.pending_reactions
            .insert((chat_id, story_id), (snapshot, previous_emoji));
        Some(snapshot)
    }

    /// 反应请求成功：丢掉回滚点。
    pub fn finish_reaction(&mut self, chat_id: i64, story_id: i32) {
        self.pending_reactions.remove(&(chat_id, story_id));
    }

    /// 反应请求失败：还原到请求发出前的样子，返回是否真的回滚了。
    pub fn fail_reaction(&mut self, chat_id: i64, story_id: i32) -> bool {
        let Some((snapshot, emoji)) = self.pending_reactions.remove(&(chat_id, story_id)) else {
            return false;
        };
        self.restore_reaction_state(chat_id, story_id, snapshot, emoji);
        true
    }

    /// 是否还有未回包的反应请求（调试 / 单测用）。
    pub fn has_pending_reaction(&self, chat_id: i64, story_id: i32) -> bool {
        self.pending_reactions.contains_key(&(chat_id, story_id))
    }

    pub fn self_chat_id(&self) -> Option<i64> {
        self.self_chat
    }

    /// 记录自己的私聊（getMe → createPrivateChat）：标题栏自己的圆环与排序靠它。
    pub fn set_self_chat(&mut self, chat_id: i64) {
        if self.self_chat == Some(chat_id) {
            return;
        }
        self.self_chat = Some(chat_id);
        self.touch();
    }

    /// 切换账户：整套状态（活跃故事 / 已看记录 / 自己的私聊）都要丢掉，
    /// 之后按新账户重新走 loadActiveStories 播种，不能把上一个账户的圆环留在界面上。
    pub fn reset(&mut self) {
        self.entries.clear();
        self.viewed.clear();
        self.self_chat = None;
        self.pending_reactions.clear();
        self.touch();
    }

    /// 回填会话身份（标题 / 配色 / 头像），供标题栏叠加与故事横条画头像。
    pub fn set_identity(
        &mut self,
        chat_id: i64,
        title: String,
        accent: u8,
        photo: Option<AvatarPhoto>,
    ) {
        let Some(entry) = self.entries.get_mut(&chat_id) else {
            return;
        };
        let changed = entry.title != title || entry.accent != accent;
        entry.title = title;
        entry.accent = accent;
        if photo.is_some() {
            entry.photo = photo;
        }
        if changed {
            self.touch();
        }
    }

    pub fn chat(&self, chat_id: i64) -> Option<&ChatStories> {
        self.entries.get(&chat_id)
    }

    /// 回填发布者公开用户名（私聊取 user.username，频道 / 群取 supergroup.username）。
    ///
    /// 只在拿到非空用户名时写入；清空是合法状态（对方取消了用户名），所以空串也照写，
    /// 但 None 表示「还不知道」，保持原值不动，避免一次没拉到就把已有用户名抹掉。
    pub fn set_username(&mut self, chat_id: i64, username: Option<String>) {
        let Some(entry) = self.entries.get_mut(&chat_id) else {
            return;
        };
        if let Some(username) = username {
            if entry.username.as_deref() != Some(username.as_str()) {
                entry.username = Some(username);
                self.touch();
            }
        }
    }

    /// 该会话可用的故事链接用户名（播放器「复制链接」入口的唯一判定，V1）。
    pub fn story_username(&self, chat_id: i64) -> Option<&str> {
        self.entries
            .get(&chat_id)?
            .username
            .as_deref()
            .filter(|username| !username.is_empty())
    }

    /// 圆环状态：未读判定把「本地已看」算进去。
    pub fn state(&self, chat_id: i64) -> Option<StoryChatState> {
        let entry = self.entries.get(&chat_id)?;
        let viewed = self.viewed.get(&chat_id);
        // 分段数 = 活跃故事条数；未读条数按「story_id > max_read 且本地没看过」逐条数，
        // 圆环配色也只看它，避免出现「整环是绿的却一段亮的都没有」。
        let unread_count = entry
            .items
            .iter()
            .filter(|item| {
                (item.story_id as i64) > entry.max_read_story_id
                    && !viewed
                        .map(|ids| ids.contains(&item.story_id))
                        .unwrap_or(false)
            })
            .count();
        Some(StoryChatState {
            // 一条未读都不剩（服务端水位已过 / 本地都看过）→ 整环转灰。
            unread: unread_count > 0,
            live: entry.live,
            total: entry.items.len().min(u8::MAX as usize) as u8,
            unread_count: unread_count.min(u8::MAX as usize) as u8,
        })
    }

    /// 排序：自己的故事固定最前，其余按 order 倒序。
    pub fn ordered_chat_ids(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self
            .entries
            .values()
            .filter(|entry| entry.in_story_list)
            .map(|entry| entry.chat_id)
            .collect();
        ids.sort_by(|a, b| {
            let order_a = self.entries.get(a).map(|entry| entry.order).unwrap_or(0);
            let order_b = self.entries.get(b).map(|entry| entry.order).unwrap_or(0);
            order_b.cmp(&order_a).then(b.cmp(a))
        });
        if let Some(self_id) = self.self_chat {
            if self.entries.contains_key(&self_id) {
                ids.retain(|id| *id != self_id);
                ids.insert(0, self_id);
            }
        }
        ids
    }

    /// 全部有活跃故事的会话 id（不按动态列表过滤）。
    ///
    /// 会话列表行的圆环用它：某个对话的故事可能不在主动态列表里（
    /// getChatStoryState 同样不看 inStoryList），只有标题栏叠加 /「更多动态」
    /// 横条才要求属于动态列表。
    pub fn all_chat_ids(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self.entries.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// 播放列表：当前会话的故事（克隆给播放器，播放期间不随 store 变化）。
    pub fn items(&self, chat_id: i64) -> Vec<StoryItem> {
        self.entries
            .get(&chat_id)
            .map(|entry| entry.items.clone())
            .unwrap_or_default()
    }

    pub fn replace_items(&mut self, chat_id: i64, items: Vec<StoryItem>) {
        if let Some(entry) = self.entries.get_mut(&chat_id) {
            entry.items = items;
            entry.live = entry.items.iter().any(|item| item.kind == StoryKind::Live);
            self.touch();
        }
    }

    /// 设置服务端未读标记（调试钩子 / 本地即时反馈用；不改已查看记录）。
    pub fn set_unread(&mut self, chat_id: i64, unread: bool) {
        if let Some(entry) = self.entries.get_mut(&chat_id) {
            entry.unread = unread;
        }
        self.touch();
    }

    /// 逐条查看后本地即时标记（服务端 update 到达前的反馈）：
    /// 全部故事都看过时 unread 立刻变 false（圆环变灰）。
    pub fn mark_viewed(&mut self, chat_id: i64, story_id: i32) {
        if !self.entries.contains_key(&chat_id) {
            return;
        }
        let ids = self.viewed.entry(chat_id).or_default();
        if ids.contains(&story_id) {
            return;
        }
        ids.push(story_id);
        let entry_ids: Vec<i32> = self
            .entries
            .get(&chat_id)
            .map(|entry| entry.items.iter().map(|item| item.story_id).collect())
            .unwrap_or_default();
        let all_viewed = !entry_ids.is_empty() && entry_ids.iter().all(|id| ids.contains(id));
        if all_viewed {
            if let Some(entry) = self.entries.get_mut(&chat_id) {
                entry.unread = false;
            }
        }
        self.touch();
    }

    /// updateChatActiveStories / getChatActiveStories 的 JSON 入站。
    ///
    /// active.stories 只是 storyInfo（id/date/is_live），足够驱动圆环；
    /// 播放器需要的封面/文案由 apply_story 或资料页数据补。
    pub fn apply_active_stories(&mut self, active: &Value) {
        let chat_id = int_field(active, "chat_id").unwrap_or(0);
        if chat_id == 0 {
            return;
        }
        let max_read = int_field(active, "max_read_story_id").unwrap_or(0);
        let list_present = active
            .get("list")
            .map(|list| !list.is_null())
            .unwrap_or(false);
        let order = int_field(active, "order").unwrap_or(0);
        let raw_items = active
            .get("stories")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let prev = self.entries.get(&chat_id).cloned();
        let mut items: Vec<StoryItem> = Vec::with_capacity(raw_items.len());
        for raw in &raw_items {
            let Some(story_id) = int_field(raw, "story_id").or_else(|| int_field(raw, "id")) else {
                continue;
            };
            // 同一个 story 已经有完整内容时保留它（避免把封面清空）。
            if let Some(existing) = prev.as_ref().and_then(|prev| {
                prev.items
                    .iter()
                    .find(|item| item.story_id as i64 == story_id)
            }) {
                items.push(existing.clone());
                continue;
            }
            let is_live = raw.get("is_live").and_then(Value::as_bool).unwrap_or(false);
            items.push(StoryItem {
                story_id: story_id as i32,
                poster_chat_id: chat_id,
                date: int_field(raw, "date").unwrap_or(0),
                kind: if is_live {
                    StoryKind::Live
                } else {
                    StoryKind::Unsupported
                },
                gradient: story_id.rem_euclid(7) as u8,
                ..Default::default()
            });
        }
        if items.is_empty() {
            if self.entries.remove(&chat_id).is_some() {
                self.touch();
            }
            return;
        }
        let viewed = self.viewed.get(&chat_id);
        let unread = items.iter().any(|item| {
            (item.story_id as i64) > max_read
                && !viewed
                    .map(|ids| ids.contains(&item.story_id))
                    .unwrap_or(false)
        });
        let live = items.iter().any(|item| item.kind == StoryKind::Live);
        let title = prev
            .as_ref()
            .map(|entry| entry.title.clone())
            .unwrap_or_default();
        let accent = prev.as_ref().map(|entry| entry.accent).unwrap_or(0);
        // 用户名在 prev 被 photo 取走之前先读出来（chatActiveStories 不带它，
        // 只沿用上一轮 set_username 的结果，不在这里重新推断）。
        let username = prev.as_ref().and_then(|entry| entry.username.clone());
        let photo = prev.and_then(|entry| entry.photo);
        self.entries.insert(
            chat_id,
            ChatStories {
                chat_id,
                title,
                accent,
                photo,
                unread,
                live,
                order,
                in_story_list: list_present && order != 0,
                max_read_story_id: max_read,
                username,
                items,
            },
        );
        self.touch();
    }

    /// getChatPostedToChatPageStories（stories 响应）的 JSON 入站：
    /// 完整 story 对象，直接覆盖该会话的播放列表并补齐身份字段。
    pub fn apply_posted_stories(&mut self, chat_id: i64, posted: &Value) {
        let Some(list) = posted.get("stories").and_then(Value::as_array) else {
            return;
        };
        let items: Vec<StoryItem> = list.iter().filter_map(StoryItem::from_json).collect();
        if items.is_empty() {
            return;
        }
        let live = items.iter().any(|item| item.kind == StoryKind::Live);
        let entry = self.entries.entry(chat_id).or_default();
        entry.chat_id = chat_id;
        entry.items = items;
        entry.live = live;
        self.touch();
    }

    /// 对某条故事就地应用反应改动（播放器 / store 两份数据一起改）。
    ///
    /// 播放器打开时拿的是快照，store 里是同一批条目：两边必须一起改，
    /// 否则关掉播放器再打开会看到旧的红心。返回旧快照供失败回滚。
    pub fn set_reaction(
        &mut self,
        chat_id: i64,
        story_id: i32,
        target: Option<&str>,
    ) -> Option<ReactionSnapshot> {
        let entry = self.entries.get_mut(&chat_id)?;
        let slot = entry
            .items
            .iter_mut()
            .find(|item| item.story_id == story_id)?;
        let snapshot = apply_reaction(slot, target);
        self.touch();
        Some(snapshot)
    }

    /// 反应失败回滚到请求发出前的样子。
    pub fn restore_reaction_state(
        &mut self,
        chat_id: i64,
        story_id: i32,
        snapshot: ReactionSnapshot,
        emoji: Option<String>,
    ) {
        let Some(entry) = self.entries.get_mut(&chat_id) else {
            return;
        };
        let Some(slot) = entry
            .items
            .iter_mut()
            .find(|item| item.story_id == story_id)
        else {
            return;
        };
        restore_reaction(slot, snapshot);
        if snapshot.liked {
            slot.reaction_emoji = emoji;
        }
        self.touch();
    }

    /// 打开单条消息里的转发故事（messageStory）：并入对应会话的播放列表。
    pub fn apply_story(&mut self, story: &Value) {
        let Some(item) = StoryItem::from_json(story) else {
            return;
        };
        let chat_id = item.poster_chat_id;
        let entry = self.entries.entry(chat_id).or_default();
        entry.chat_id = chat_id;
        // 播放列表里已经有的占位条目（active stories 只给 storyInfo，没有内容）
        // 必须被完整 story 替换，否则播放器永远是空封面。
        match entry
            .items
            .iter_mut()
            .find(|existing| existing.story_id == item.story_id)
        {
            Some(slot) => *slot = item,
            None => entry.items.push(item),
        }
        entry.live = entry
            .items
            .iter()
            .any(|story| story.kind == StoryKind::Live);
        self.touch();
    }
}

/// 从 JSON pointer 取整数（缺失 / null 返回 0）。
fn int_field_at(value: &Value, pointer: &str) -> i64 {
    value
        .pointer(pointer)
        .and_then(crate::store::models::int_of)
        .unwrap_or(0)
}

/// 故事相对时间：
/// 刚刚 / 12m / 5h / 3d / 2w / 4mo / 1y。
pub fn story_relative_time(unix_seconds: i64) -> String {
    if unix_seconds <= 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let diff = (now - unix_seconds).max(0);
    if diff < 60 {
        return crate::i18n::tr_own("刚刚");
    }
    if diff < 3_600 {
        return format!("{}m", diff / 60);
    }
    if diff < 86_400 {
        return format!("{}h", diff / 3_600);
    }
    if diff < 604_800 {
        return format!("{}d", diff / 86_400);
    }
    if diff < 2_592_000 {
        return format!("{}w", diff / 604_800);
    }
    if diff < 31_536_000 {
        return format!("{}mo", diff / 2_592_000);
    }
    format!("{}y", diff / 31_536_000)
}

/// 观看 / 反应数缩写：999 → 999，1200 → 1.2k。
pub fn story_count_text(count: i64) -> String {
    if count <= 0 {
        return "0".to_owned();
    }
    if count < 1_000 {
        return count.to_string();
    }
    if count < 1_000_000 {
        let value = count as f64 / 1_000.0;
        return if value < 10.0 {
            format_trimmed_float(value, "k")
        } else {
            format!("{}k", value as i64)
        };
    }
    let value = count as f64 / 1_000_000.0;
    if value < 10.0 {
        format_trimmed_float(value, "m")
    } else {
        format!("{}m", value as i64)
    }
}

fn format_trimmed_float(value: f64, suffix: &str) -> String {
    let text = format!("{value:.1}");
    let trimmed = text.strip_suffix(".0").unwrap_or(&text);
    format!("{trimmed}{suffix}")
}

/// 故事的一条互动（getStoryInteractions 的 storyInteraction）。
///
/// 观看者弹窗只需要「谁、什么时候、有没有反应、是看还是转发」，因此不保留整个
/// Message / Story 对象（转发 / 转发成故事的负载用不上，还会把大对象带进 UI 状态）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoryViewerEntry {
    /// 观看者是用户时的 user id（messageSenderUser）；否则 0
    pub user_id: i64,
    /// 观看者是频道 / 群组身份时的 chat id（messageSenderChat）；否则 0
    pub chat_id: i64,
    /// 互动发生的时间（Unix 秒）
    pub date: i64,
    /// 这次互动选中的反应 emoji（storyInteractionTypeView.chosen_reaction_type）
    pub reaction: Option<String>,
    /// 互动类型：观看 / 转发 / 转发成新故事
    pub kind: StoryInteractionKind,
}

/// 互动类型（storyInteractionType 的三个变体）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StoryInteractionKind {
    #[default]
    View,
    Forward,
    Repost,
}

/// getStoryInteractions 的一页回包。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoryInteractionsPage {
    /// 互动总数（TDLib 标注为近似值）
    pub total_count: i32,
    /// 其中带反应的数量（免费用户对过期故事只能看到它，看不到名单）
    pub total_reaction_count: i32,
    pub entries: Vec<StoryViewerEntry>,
    /// 下一页游标；空串表示没有更多
    pub next_offset: String,
}

/// 一条故事的反应快照（乐观更新 / 回滚用）。
///
/// 回滚必须是「还原成改动前的样子」而不是「再取反一次」：请求失败时中间可能还夹着
/// 服务端 updateStory，再取反会把别人的反应也算到自己头上。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReactionSnapshot {
    pub liked: bool,
    pub reaction_count: i32,
}

/// story.chosen_reaction_type → 自己选中的反应 emoji。
///
/// 自定义 emoji 反应按「有反应」处理但拿不到文本（返回空串），爱心照样画亮；
/// 再点一次取消时用空串等值判定。
pub fn chosen_reaction_emoji(value: &Value) -> Option<String> {
    let reaction = value.get("chosen_reaction_type")?;
    if reaction.is_null() {
        return None;
    }
    Some(
        reaction
            .get("emoji")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    )
}

/// 解析 getStoryInteractions 的回包（storyInteractions）。
///
/// 入站是只读 JSON：actor_id 可能是 messageSenderUser / messageSenderChat，
/// 结构不认识的一律跳过，宁可少画一行也不要猜。
pub fn parse_story_interactions(value: &Value) -> StoryInteractionsPage {
    let mut page = StoryInteractionsPage {
        total_count: int_field(value, "total_count").unwrap_or(0) as i32,
        total_reaction_count: int_field(value, "total_reaction_count").unwrap_or(0) as i32,
        next_offset: value
            .get("next_offset")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        entries: Vec::new(),
    };
    let Some(list) = value.get("interactions").and_then(Value::as_array) else {
        return page;
    };
    for raw in list {
        let actor = raw.get("actor_id");
        let user_id = actor
            .and_then(|actor| int_field(actor, "user_id"))
            .unwrap_or(0);
        let chat_id = actor
            .and_then(|actor| int_field(actor, "chat_id"))
            .unwrap_or(0);
        if user_id == 0 && chat_id == 0 {
            continue;
        }
        let ty = raw.get("type");
        let kind = match ty.and_then(|ty| ty.get("@type")).and_then(Value::as_str) {
            Some("storyInteractionTypeForward") => StoryInteractionKind::Forward,
            Some("storyInteractionTypeRepost") => StoryInteractionKind::Repost,
            Some("storyInteractionTypeView") => StoryInteractionKind::View,
            _ => continue,
        };
        let reaction = ty
            .and_then(|ty| ty.get("chosen_reaction_type"))
            .filter(|reaction| !reaction.is_null())
            .map(|reaction| {
                reaction
                    .get("emoji")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            });
        page.entries.push(StoryViewerEntry {
            user_id,
            chat_id,
            date: int_field(raw, "interaction_date").unwrap_or(0),
            reaction,
            kind,
        });
    }
    page
}

/// 把一条故事的反应切成 `target`（None = 取消），返回改动前的快照。
///
/// 规则：点同一个 emoji = 取消、点不同 emoji = 切换（数量不变）、
/// 没反应时点 = 加一个。返回旧快照供失败回滚。
pub fn apply_reaction(item: &mut StoryItem, target: Option<&str>) -> ReactionSnapshot {
    let snapshot = ReactionSnapshot {
        liked: item.liked,
        reaction_count: item.reaction_count,
    };
    let current = if item.liked {
        Some(item.reaction_emoji.clone().unwrap_or_default())
    } else {
        None
    };
    match (current.as_deref(), target) {
        // 已有反应，且点的是同一个 emoji（含自定义 emoji 的空串等值）→ 取消。
        (Some(have), Some(want)) if have == want => {
            item.liked = false;
            item.reaction_emoji = None;
            item.reaction_count = (item.reaction_count - 1).max(0);
        }
        // 已有反应，换一个 emoji → 只是换，不动总数。
        (Some(_), Some(want)) => {
            item.liked = true;
            item.reaction_emoji = Some(want.to_owned());
        }
        (None, Some(want)) => {
            item.liked = true;
            item.reaction_emoji = Some(want.to_owned());
            item.reaction_count = item.reaction_count.saturating_add(1);
        }
        // 服务端只允许「取消自己已有的反应」：本来没反应时取消是空操作。
        (Some(_), None) => {
            item.liked = false;
            item.reaction_emoji = None;
            item.reaction_count = (item.reaction_count - 1).max(0);
        }
        (None, None) => {}
    }
    snapshot
}

/// 回滚到快照时的反应（请求失败用）。
pub fn restore_reaction(item: &mut StoryItem, snapshot: ReactionSnapshot) {
    item.liked = snapshot.liked;
    item.reaction_count = snapshot.reaction_count;
    if !snapshot.liked {
        item.reaction_emoji = None;
    }
}

/// 示例数据种子（写到 store::mock；UI 只认这里的固定会话 id）。
#[cfg(any(feature = "demo", test))]
#[derive(Debug, Clone, Copy)]
pub struct DemoStoryChat {
    pub chat_id: i64,
    pub title: &'static str,
    pub accent: u8,
    pub unread: bool,
    pub live: bool,
    pub count: usize,
    pub order: i64,
}

/// 自己的私聊（示例数据里复用「保存的消息」会话 id）。
#[cfg(any(feature = "demo", test))]
pub const DEMO_SELF_CHAT_ID: i64 = 1001;

/// 示例数据：自己 3 段 + 联系人未读 / 已看 / 直播 + 超过 3 个触发「更多动态」箭头。
#[cfg(any(feature = "demo", test))]
pub fn demo() -> StoryStore {
    let mut store = StoryStore::default();
    let seeds = crate::store::mock::mock_story_chats();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    for seed in seeds {
        let items = demo_items(seed, now);
        store.entries.insert(
            seed.chat_id,
            ChatStories {
                chat_id: seed.chat_id,
                title: seed.title.to_owned(),
                accent: seed.accent,
                photo: None,
                unread: seed.unread,
                live: seed.live,
                order: seed.order,
                in_story_list: true,
                // 示例数据：未读会话按「全部未读」分段，已读会话所有段落灰。
                max_read_story_id: if seed.unread { 0 } else { i64::MAX },
                // 示例数据没有公开用户名：播放器因此不画「复制链接」，与普通私聊一致。
                username: None,
                items,
            },
        );
    }
    store.self_chat = Some(DEMO_SELF_CHAT_ID);
    store.touch();
    store
}

/// 生成一段会话的演示故事（照片 / 视频 / 直播混合）。
#[cfg(any(feature = "demo", test))]
fn demo_items(seed: DemoStoryChat, now: i64) -> Vec<StoryItem> {
    let captions = [
        "今天的光线很好，随手记录了一下。",
        "路过的街角，颜色刚好对上了。",
        "把这一周的碎片拼在一起。",
        "晚上试着做了新的排版。",
        "周末去山里走了很久。",
    ];
    let count = seed.count.max(1);
    (0..count)
        .map(|index| {
            let story_id = (seed.chat_id as i32) * 100 + index as i32 + 1;
            let live = seed.live && index == 0;
            let video = !live && index % 3 == 2;
            let kind = if live {
                StoryKind::Live
            } else if video {
                StoryKind::Video
            } else {
                StoryKind::Photo
            };
            StoryItem {
                story_id,
                poster_chat_id: seed.chat_id,
                date: now - (index as i64) * 1_800 - 60,
                kind,
                caption: captions[(seed.chat_id as usize + index) % captions.len()].to_owned(),
                photo: None,
                duration: if video { 12.0 } else { 0.0 },
                can_be_replied: seed.chat_id != DEMO_SELF_CHAT_ID,
                can_be_deleted: seed.chat_id == DEMO_SELF_CHAT_ID,
                liked: false,
                reaction_emoji: None,
                view_count: if seed.chat_id == DEMO_SELF_CHAT_ID {
                    128 + index as i32 * 37
                } else {
                    0
                },
                reaction_count: if seed.chat_id == DEMO_SELF_CHAT_ID {
                    6 + index as i32
                } else {
                    0
                },
                photo_tiers: Vec::new(),
                video: None,
                animation: false,
                gradient: ((seed.chat_id as usize + index * 3) % 7) as u8,
            }
        })
        .collect()
}

#[cfg(test)]
mod media_tests {
    use super::*;
    use serde_json::json;

    fn photo_size(width: i64, height: i64, file_id: i64, size: i64) -> Value {
        json!({
            "@type": "photoSize",
            "type": "x",
            "width": width,
            "height": height,
            "photo": { "@type": "file", "id": file_id, "size": size, "expected_size": size }
        })
    }

    /// 视频故事必须保留原始文件（流式播放只认 file_id + size + 宽高）。
    #[test]
    fn video_story_keeps_stream_file() {
        let story = json!({
            "id": 42,
            "poster_chat_id": 7,
            "date": 1_700_000_000,
            "content": {
                "@type": "storyContentVideo",
                "video": {
                    "duration": 12.5,
                    "width": 720,
                    "height": 1280,
                    "is_animation": false,
                    "video": {
                        "@type": "file",
                        "id": 99,
                        "size": 4_000_000,
                        "expected_size": 4_000_000
                    },
                    "thumbnail": {
                        "file": { "@type": "file", "id": 98, "size": 12_000, "expected_size": 12_000 }
                    },
                    "minithumbnail": { "data": "AAAA" }
                }
            }
        });
        let item = StoryItem::from_json(&story).expect("story parses");
        let video = item.video.expect("video file kept");
        assert_eq!(video.file_id, 99);
        assert_eq!(video.size, 4_000_000);
        assert_eq!((video.width, video.height), (720, 1280));
        assert!(!item.animation);
        assert!((item.duration - 12.5).abs() < 0.01);
    }

    /// 照片尺寸档按「最长边」从小到大排，progressive 档（没有 file 对象）跳过。
    #[test]
    fn photo_story_sorts_tiers_small_to_large() {
        let story = json!({
            "id": 5,
            "content": {
                "@type": "storyContentPhoto",
                "photo": {
                    "sizes": [
                        photo_size(1280, 2276, 3, 900_000),
                        photo_size(320, 569, 1, 40_000),
                        photo_size(640, 1138, 2, 260_000),
                        {
                            "@type": "photoSizeProgressive",
                            "type": "y",
                            "width": 720,
                            "height": 1280,
                            "sizes": [1, 2, 3]
                        }
                    ],
                    "minithumbnail": { "data": "AAAA" }
                }
            }
        });
        let item = StoryItem::from_json(&story).expect("story parses");
        let ids: Vec<i32> = item.photo_tiers.iter().map(|tier| tier.file_id).collect();
        assert_eq!(ids, vec![1, 2, 3]);
        // 封面走 AvatarPhoto::from_json(720)：最长边刚够 720 的档位（1138 → id 2）。
        assert_eq!(item.photo.as_ref().map(|photo| photo.file_id), Some(2));
    }

    /// 不在动态列表里的会话（order=0 / 没有 list）也要能被 all_chat_ids 找到：
    /// 会话列表行的圆环按这个集合画，标题栏才只看动态列表。
    #[test]
    fn all_chat_ids_include_chats_outside_the_story_list() {
        let mut store = StoryStore::default();
        store.apply_active_stories(&json!({
            "chat_id": 111,
            "list": { "@type": "storyListMain" },
            "order": 900,
            "max_read_story_id": 0,
            "stories": [
                { "@type": "storyInfo", "story_id": 1, "date": 10, "is_live": false }
            ]
        }));
        store.apply_active_stories(&json!({
            "chat_id": 222,
            "list": null,
            "order": 0,
            "max_read_story_id": 0,
            "stories": [
                { "@type": "storyInfo", "story_id": 5, "date": 20, "is_live": false }
            ]
        }));
        // 动态列表只收 order != 0 的那条。
        assert_eq!(store.ordered_chat_ids(), vec![111]);
        // 行圆环用全集。
        assert_eq!(store.all_chat_ids(), vec![111, 222]);
    }

    /// 圆环分段：条数 = 活跃动态条数；未读段 = story_id 大于服务端水位的那几条。
    /// 一个用户发 3 条、读到第 1 条时，环应是「1 灰 + 2 未读」，不是整圈亮。
    #[test]
    fn ring_segments_follow_story_counts_and_read_watermark() {
        let mut store = StoryStore::default();
        store.apply_active_stories(&json!({
            "chat_id": 9,
            "list": { "@type": "storyListMain" },
            "order": 500,
            "max_read_story_id": 1,
            "stories": [
                { "@type": "storyInfo", "story_id": 1, "date": 10, "is_live": false },
                { "@type": "storyInfo", "story_id": 2, "date": 20, "is_live": false },
                { "@type": "storyInfo", "story_id": 3, "date": 30, "is_live": false }
            ]
        }));
        let state = store.state(9).expect("chat has stories");
        assert_eq!(state.total, 3);
        assert_eq!(state.unread_count, 2);
        assert!(state.unread);

        // 逐条看过之后未读段数归零，圆环整体变灰。
        for story_id in [2, 3] {
            store.mark_viewed(9, story_id);
        }
        let state = store.state(9).expect("chat has stories");
        assert_eq!(state.total, 3);
        assert_eq!(state.unread_count, 0);
        assert!(!state.unread);

        // 直播会话整圈红，状态里仍是 1 段（live 时 total = unread = 1）。
        store.apply_active_stories(&json!({
            "chat_id": 10,
            "list": { "@type": "storyListMain" },
            "order": 400,
            "max_read_story_id": 0,
            "stories": [
                { "@type": "storyInfo", "story_id": 1, "date": 10, "is_live": true }
            ]
        }));
        let state = store.state(10).expect("live chat has stories");
        assert!(state.live);
        assert_eq!(state.total, 1);
    }

    /// 完整 story 必须顶掉同 id 的 storyInfo 占位，否则播放器永远没有内容。
    #[test]
    fn full_story_replaces_the_info_placeholder() {
        let mut store = StoryStore::default();
        store.apply_active_stories(&json!({
            "chat_id": 7,
            "list": { "@type": "storyListMain" },
            "order": 1,
            "max_read_story_id": 0,
            "stories": [
                { "@type": "storyInfo", "story_id": 45, "date": 10, "is_live": false }
            ]
        }));
        assert_eq!(store.items(7)[0].kind, StoryKind::Unsupported);
        store.apply_story(&json!({
            "id": 45,
            "poster_chat_id": 7,
            "date": 10,
            "content": {
                "@type": "storyContentPhoto",
                "photo": {
                    "sizes": [photo_size(320, 569, 1, 40_000)]
                }
            }
        }));
        let items = store.items(7);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, StoryKind::Photo);
    }

    /// 切账户必须整套清空：旧账户的圆环不能留在新账户的列表上。
    #[test]
    fn reset_drops_every_entry_and_the_self_chat() {
        let mut store = StoryStore::default();
        store.set_self_chat(5_895_998_976_i64);
        store.apply_active_stories(&json!({
            "chat_id": 5_895_998_976_i64,
            "list": { "@type": "storyListMain" },
            "order": 5,
            "max_read_story_id": 0,
            "stories": [
                { "@type": "storyInfo", "story_id": 1, "date": 10, "is_live": false }
            ]
        }));
        assert!(!store.is_empty());
        store.reset();
        assert!(store.is_empty());
        assert_eq!(store.self_chat_id(), None);
        assert!(store.all_chat_ids().is_empty());
    }

    /// 下载中的 file 没有 size 时用 expected_size 兜底；没有 id 直接丢弃。
    #[test]
    fn media_file_falls_back_to_expected_size() {
        let file = json!({ "@type": "file", "id": 11, "expected_size": 777 });
        let media = StoryMediaFile::from_json(&file).expect("file parses");
        assert_eq!(media.size, 777);
        assert_eq!(StoryMediaFile::from_json(&json!({ "@type": "file" })), None);
    }

    /// 反应：没反应时点 → 加一个；点同一个 emoji → 取消；换 emoji → 只切换不计数。
    #[test]
    fn reaction_toggles_the_way_the_story_button_expects() {
        let mut item = StoryItem {
            story_id: 1,
            reaction_count: 4,
            ..Default::default()
        };
        // 允许侧：从无到有。
        let snapshot = apply_reaction(&mut item, Some("❤"));
        assert!(item.liked);
        assert_eq!(item.reaction_emoji.as_deref(), Some("❤"));
        assert_eq!(item.reaction_count, 5);
        // 点同一个 emoji = 取消（不是再点一次就不管了）。
        let snapshot2 = apply_reaction(&mut item, Some("❤"));
        assert!(!item.liked);
        assert_eq!(item.reaction_emoji, None);
        assert_eq!(item.reaction_count, 4);
        assert_eq!(snapshot2.reaction_count, 5);
        // 换一个 emoji：只是切换，总数不变。
        apply_reaction(&mut item, Some("❤"));
        apply_reaction(&mut item, Some("🔥"));
        assert!(item.liked);
        assert_eq!(item.reaction_emoji.as_deref(), Some("🔥"));
        assert_eq!(item.reaction_count, 5);
        // 回滚到第一次的快照。
        restore_reaction(&mut item, snapshot);
        assert!(!item.liked);
        assert_eq!(item.reaction_count, 4);
        assert_eq!(item.reaction_emoji, None);
    }

    /// 拒绝侧：本来没有反应时「取消」是空操作，计数不能被压成负数。
    #[test]
    fn cancel_without_reaction_keeps_counts() {
        let mut item = StoryItem {
            story_id: 2,
            reaction_count: 0,
            ..Default::default()
        };
        let snapshot = apply_reaction(&mut item, None);
        assert!(!item.liked);
        assert_eq!(item.reaction_count, 0);
        restore_reaction(&mut item, snapshot);
        assert_eq!(item.reaction_count, 0);
    }

    /// chosen_reaction_type：emoji 反应取 emoji 文本，自定义 emoji / null 的边界。
    #[test]
    fn chosen_reaction_emoji_handles_custom_and_null() {
        assert_eq!(chosen_reaction_emoji(&json!({})), None);
        assert_eq!(
            chosen_reaction_emoji(&json!({ "chosen_reaction_type": Value::Null })),
            None
        );
        assert_eq!(
            chosen_reaction_emoji(&json!({
                "chosen_reaction_type": { "@type": "reactionTypeEmoji", "emoji": "❤" }
            })),
            Some("❤".to_owned())
        );
        assert_eq!(
            chosen_reaction_emoji(&json!({
                "chosen_reaction_type": { "@type": "reactionTypeCustomEmoji", "custom_emoji_id": 7 }
            })),
            Some(String::new())
        );
    }

    /// 完整 story 的 liked 必须和 chosen_reaction_type 同源：两处口径不一致会让
    /// 「红心亮着却取消不掉」。
    #[test]
    fn story_parse_fills_liked_and_emoji_together() {
        let story = json!({
            "id": 9,
            "poster_chat_id": 3,
            "date": 5,
            "content": { "@type": "storyContentPhoto", "photo": { "sizes": [] } },
            "chosen_reaction_type": { "@type": "reactionTypeEmoji", "emoji": "🔥" },
            "interaction_info": { "view_count": 10, "reaction_count": 2 }
        });
        let item = StoryItem::from_json(&story).expect("story parses");
        assert!(item.liked);
        assert_eq!(item.reaction_emoji.as_deref(), Some("🔥"));
        assert_eq!(item.reaction_count, 2);
        let plain = StoryItem::from_json(&json!({
            "id": 10,
            "poster_chat_id": 3,
            "date": 5,
            "content": { "@type": "storyContentPhoto", "photo": { "sizes": [] } }
        }))
        .expect("story parses");
        assert!(!plain.liked);
        assert_eq!(plain.reaction_emoji, None);
    }

    /// getStoryInteractions 回包：actor 两种身份都要认，类型不认识的整条跳过。
    #[test]
    fn story_interactions_parse_actors_and_kinds() {
        let page = parse_story_interactions(&json!({
            "total_count": 3,
            "total_reaction_count": 2,
            "next_offset": "next",
            "interactions": [
                {
                    "@type": "storyInteraction",
                    "actor_id": { "@type": "messageSenderUser", "user_id": 1 },
                    "interaction_date": 100,
                    "type": { "@type": "storyInteractionTypeView",
                              "chosen_reaction_type": { "@type": "reactionTypeEmoji", "emoji": "❤" } }
                },
                {
                    "@type": "storyInteraction",
                    "actor_id": { "@type": "messageSenderChat", "chat_id": -100 },
                    "interaction_date": 200,
                    "type": { "@type": "storyInteractionTypeForward" }
                },
                {
                    "@type": "storyInteraction",
                    "actor_id": { "@type": "messageSenderUser", "user_id": 2 },
                    "interaction_date": 300,
                    "type": { "@type": "storyInteractionTypeView" }
                }
            ]
        }));
        assert_eq!(page.total_count, 3);
        assert_eq!(page.total_reaction_count, 2);
        assert_eq!(page.next_offset, "next");
        assert_eq!(page.entries.len(), 3);
        assert_eq!(page.entries[0].user_id, 1);
        assert_eq!(page.entries[0].reaction.as_deref(), Some("❤"));
        assert_eq!(page.entries[1].chat_id, -100);
        assert_eq!(page.entries[1].kind, StoryInteractionKind::Forward);
        assert_eq!(page.entries[2].reaction, None);
        assert_eq!(page.entries[2].kind, StoryInteractionKind::View);
    }

    /// 拒绝侧：actor 认不出来 / 类型没写的一条都不进列表，宁可少画也不猜。
    #[test]
    fn story_interactions_skip_unknown_actors() {
        let page = parse_story_interactions(&json!({
            "total_count": 1,
            "interactions": [
                { "@type": "storyInteraction", "actor_id": { "@type": "messageSenderUser" },
                  "type": { "@type": "storyInteractionTypeView" } },
                { "@type": "storyInteraction", "actor_id": { "@type": "messageSenderUser", "user_id": 4 },
                  "type": { "@type": "unknownType" } }
            ]
        }));
        assert_eq!(page.total_count, 1);
        assert!(page.entries.is_empty());
    }

    /// 在飞请求期间连点第二下不生效；失败回滚到请求发出前的状态（两个方向）。
    #[test]
    fn pending_reaction_blocks_double_click_and_rolls_back() {
        let mut store = StoryStore::default();
        store.apply_active_stories(&json!({
            "chat_id": 5,
            "list": { "@type": "storyListMain" },
            "order": 3,
            "max_read_story_id": 0,
            "stories": [ { "@type": "storyInfo", "story_id": 7, "date": 10, "is_live": false } ]
        }));
        // 允许侧：第一次点上去（无 → 有），计数 +1。
        assert!(store.begin_reaction(5, 7, Some("❤")).is_some());
        let item = store.items(5)[0].clone();
        assert!(item.liked);
        assert_eq!(item.reaction_emoji.as_deref(), Some("❤"));
        assert_eq!(item.reaction_count, 1);
        // 拒绝侧：请求在飞时再点一次直接不生效。
        assert!(store.begin_reaction(5, 7, None).is_none());
        assert!(store.items(5)[0].liked);
        // 失败回滚：回到「没有反应、计数 0」。
        assert!(store.fail_reaction(5, 7));
        let item = store.items(5)[0].clone();
        assert!(!item.liked);
        assert_eq!(item.reaction_emoji, None);
        assert_eq!(item.reaction_count, 0);
        // 回滚点已消费：再失败一次不重复回滚。
        assert!(!store.fail_reaction(5, 7));

        // 另一方向：取消已有反应后失败 → 红心与计数都回来。
        store.begin_reaction(5, 7, Some("❤"));
        store.finish_reaction(5, 7);
        assert!(store.items(5)[0].liked);
        store.begin_reaction(5, 7, None);
        assert!(!store.items(5)[0].liked);
        assert!(store.fail_reaction(5, 7));
        let item = store.items(5)[0].clone();
        assert!(item.liked);
        assert_eq!(item.reaction_emoji.as_deref(), Some("❤"));
        assert_eq!(item.reaction_count, 1);
    }

    /// 用户名：None 表示「还不知道」，不能把已有用户名抹掉；空串才是「确实没有」。
    #[test]
    fn username_keeps_known_value_until_told_otherwise() {
        let mut store = StoryStore::default();
        store.apply_active_stories(&json!({
            "chat_id": 8,
            "list": { "@type": "storyListMain" },
            "order": 2,
            "max_read_story_id": 0,
            "stories": [ { "@type": "storyInfo", "story_id": 1, "date": 10, "is_live": false } ]
        }));
        assert_eq!(store.story_username(8), None);
        store.set_username(8, Some("nick".to_owned()));
        assert_eq!(store.story_username(8), Some("nick"));
        store.set_username(8, None);
        assert_eq!(store.story_username(8), Some("nick"));
        store.set_username(8, Some(String::new()));
        assert_eq!(store.story_username(8), None);
    }
}
