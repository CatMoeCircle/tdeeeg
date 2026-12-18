//! Profile and settings-page data requests.

use super::debug_json::CopyJsonTarget;
use super::*;
use crate::tdlib::api::td_api as td;
use crate::ui::pages::profile::ProfileCopyJsonKind;

/// 资料页五个内容列表的收集结果（媒体 / 文件 / 链接 / 音乐 / 语音）。
pub(crate) type ProfileTiles = (
    Vec<MediaTile>,
    Vec<FileRow>,
    Vec<LinkRow>,
    Vec<MusicRow>,
    Vec<VoiceRow>,
);

/// `searchChatMessages` 的返回值里挑出可展示的媒体格（照片 / 视频 / GIF）。
///
/// TDLib 的 `messages` 里每条都带完整 content：缩略图统一走
/// `store::message::media_thumbnail_of`（图片取 sizes、视频/动图取 thumbnail.file），
/// 这里按资料页小格子的尺寸传 320；没有可用缩略图的跳过。
pub(crate) fn media_tiles_from_messages(messages: &[Value]) -> ProfileTiles {
    let mut out: ProfileTiles = Default::default();
    for message in messages {
        media_tiles_from_message(message, &mut out);
    }
    out
}

/// 资料页媒体格：按 `content.@type` 从 JSON 取值（入站唯一实现）。
fn media_tiles_from_message(message: &Value, out: &mut ProfileTiles) {
    let (media, files, links, music, voice) = out;
    let Some(content) = message.get("content") else {
        return;
    };
    // 共享内容右键「在聊天中查看」需要的来源：searchChatMessages 的消息自带 chat_id / id。
    let chat_id = message.get("chat_id").and_then(Value::as_i64);
    let message_id = message.get("id").and_then(Value::as_i64);
    let kind = content
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "messagePhoto" | "messageVideo" | "messageAnimation" => {
            let media_kind = match kind {
                "messageVideo" => ProfileMediaKind::Video,
                "messageAnimation" => ProfileMediaKind::Gif,
                _ => ProfileMediaKind::Photo,
            };
            let photo = crate::store::message::media_thumbnail_of(content, kind, 320);
            let duration = content
                .pointer("/video/duration")
                .or_else(|| content.pointer("/animation/duration"))
                .and_then(Value::as_i64)
                .unwrap_or(0) as u32;
            media.push(MediaTile {
                kind: media_kind,
                photo,
                gradient: media.len() as u8 % 7,
                duration,
                chat_id,
                message_id,
            });
        }
        "messageDocument" => {
            let name = content
                .pointer("/document/file_name")
                .and_then(Value::as_str)
                .unwrap_or("文件")
                .to_owned();
            let size = content
                .pointer("/document/document/size")
                .and_then(Value::as_i64)
                .unwrap_or(0) as u64;
            files.push(FileRow {
                name,
                size_bytes: size,
                chat_id,
                message_id,
            });
        }
        "messageAudio" => {
            // JSON 兼容路径 口径：音频文件对象是 `content.audio` 里的 `audio` 字段。
            let file_id = content
                .pointer("/audio/audio/id")
                .and_then(Value::as_i64)
                .filter(|id| *id > 0 && *id <= i32::MAX as i64)
                .map(|id| id as i32);
            music.push(MusicRow {
                title: content
                    .pointer("/audio/title")
                    .and_then(Value::as_str)
                    .unwrap_or("音频")
                    .to_owned(),
                performer: content
                    .pointer("/audio/performer")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                duration: content
                    .pointer("/audio/duration")
                    .and_then(Value::as_i64)
                    .unwrap_or(0) as u32,
                cover: crate::store::message::audio_cover_from_content(content),
                file_id,
                // 音频文件字节数：边下边播按它算缓冲进度（缺失时 0 = 未知）。
                file_size: content
                    .pointer("/audio/audio/size")
                    .and_then(Value::as_i64)
                    .filter(|size| *size > 0)
                    .or_else(|| {
                        content
                            .pointer("/audio/audio/expected_size")
                            .and_then(Value::as_i64)
                    })
                    .unwrap_or(0)
                    .max(0),
                message_id,
                chat_id,
            });
        }
        "messageVoiceNote" => {
            voice.push(VoiceRow {
                title: crate::i18n::tr("AttachAudio", "语音消息"),
                duration: content
                    .pointer("/voice_note/duration")
                    .and_then(Value::as_i64)
                    .unwrap_or(0) as u32,
                chat_id,
                message_id,
            });
        }
        "messageText" => {
            // 预览字段优先读 `link_preview_options`，同时兼容 `link_preview`。
            let preview = content
                .get("link_preview_options")
                .or_else(|| content.get("link_preview"))
                .filter(|preview| {
                    !preview
                        .get("is_disabled")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                });
            if let Some(preview) = preview {
                let field =
                    |key: &str| preview.get(key).and_then(Value::as_str).unwrap_or_default();
                let url = field("url");
                if !url.is_empty() {
                    links.push(LinkRow {
                        title: field("title").to_owned(),
                        site: field("site_name").to_owned(),
                        url: url.to_owned(),
                        chat_id,
                        message_id,
                    });
                }
            }
        }
        // 富文本消息可能含多张图片 / 多个文件（TDLib 文档：同一类型的媒体都要进对应标签），
        // 这里把块里的媒体全部摊平进共享媒体列表。
        "messageRichMessage" => {
            let rich = crate::store::rich::RichMessage::from_json(
                content.get("message").unwrap_or(&Value::Null),
            );
            let mut extra: ProfileTiles = Default::default();
            rich_profile_rows(
                &rich.blocks,
                chat_id,
                message.get("id").and_then(Value::as_i64),
                &mut extra,
            );
            let (extra_media, extra_files, extra_links, extra_music, extra_voice) = extra;
            media.extend(extra_media);
            files.extend(extra_files);
            links.extend(extra_links);
            music.extend(extra_music);
            voice.extend(extra_voice);
        }
        _ => {}
    }
}

/// 富文本块 → 资料页共享媒体行（递归覆盖拼贴 / 幻灯片 / 折叠 / 引用 / 列表里的媒体）。
fn rich_profile_rows(
    blocks: &[crate::store::rich::RichBlock],
    chat_id: Option<i64>,
    message_id: Option<i64>,
    out: &mut ProfileTiles,
) {
    use crate::store::rich::RichBlock;
    for block in blocks {
        match block {
            RichBlock::Photo(photo) => {
                if let Some(thumb) = photo.thumb.clone() {
                    out.0.push(MediaTile {
                        kind: ProfileMediaKind::Photo,
                        photo: Some(thumb),
                        gradient: out.0.len() as u8 % 7,
                        duration: 0,
                        chat_id,
                        message_id,
                    });
                }
            }
            RichBlock::Collage { blocks, .. } | RichBlock::Slideshow { blocks, .. } => {
                rich_profile_rows(blocks, chat_id, message_id, out);
            }
            RichBlock::Cover(inner) => {
                rich_profile_rows(
                    std::slice::from_ref(inner.as_ref()),
                    chat_id,
                    message_id,
                    out,
                );
            }
            RichBlock::Details { blocks, .. } | RichBlock::BlockQuote { blocks, .. } => {
                rich_profile_rows(blocks, chat_id, message_id, out);
            }
            RichBlock::List(list) => {
                for item in &list.items {
                    rich_profile_rows(&item.blocks, chat_id, message_id, out);
                }
            }
            RichBlock::Video(video) | RichBlock::Animation(video) => {
                out.0.push(MediaTile {
                    kind: if video.animation {
                        ProfileMediaKind::Gif
                    } else {
                        ProfileMediaKind::Video
                    },
                    photo: video.cover.clone(),
                    gradient: out.0.len() as u8 % 7,
                    duration: video.duration.max(0) as u32,
                    chat_id,
                    message_id,
                });
            }
            RichBlock::Audio(audio) => out.3.push(MusicRow {
                title: audio.title.clone(),
                performer: audio.performer.clone(),
                duration: audio.duration.max(0) as u32,
                cover: audio.cover.clone(),
                file_id: (audio.file_id > 0).then_some(audio.file_id),
                file_size: audio.file_size.max(0),
                message_id,
                chat_id,
            }),
            RichBlock::VoiceNote(note) => out.4.push(VoiceRow {
                title: crate::i18n::tr("AttachAudio", "语音消息"),
                duration: note.duration.max(0) as u32,
                chat_id,
                message_id,
            }),
            RichBlock::Document(document) => out.1.push(FileRow {
                name: document.file_name.clone(),
                size_bytes: document.file_size.max(0) as u64,
                chat_id,
                message_id,
            }),
            RichBlock::Embedded { url, .. } | RichBlock::EmbeddedPost { url, .. } => {
                if !url.is_empty() {
                    out.2.push(LinkRow {
                        title: String::new(),
                        site: String::new(),
                        url: url.clone(),
                        chat_id,
                        message_id,
                    });
                }
            }
            _ => {}
        }
    }
}

/// 资料页标签 → `searchChatMessages` 的 filter（共享媒体六件套）。
fn profile_media_filter(tab: ProfileTabKey) -> Option<td::SearchMessagesFilter> {
    Some(match tab {
        ProfileTabKey::Media => td::SearchMessagesFilter::searchMessagesFilterPhotoAndVideo,
        ProfileTabKey::Files => td::SearchMessagesFilter::searchMessagesFilterDocument,
        ProfileTabKey::Links => td::SearchMessagesFilter::searchMessagesFilterUrl,
        ProfileTabKey::Music => td::SearchMessagesFilter::searchMessagesFilterAudio,
        ProfileTabKey::Voice => td::SearchMessagesFilter::searchMessagesFilterVoiceNote,
        ProfileTabKey::Gifs => td::SearchMessagesFilter::searchMessagesFilterAnimation,
        // 动态 / 礼物 / 成员 / 共同群组走各自的接口，不是 searchChatMessages。
        _ => return None,
    })
}

/// 该标签本地已经有内容（翻页 / 切标签时不再请求首页）。
fn profile_tab_loaded(data: &ProfileData, tab: ProfileTabKey) -> bool {
    match tab {
        ProfileTabKey::Media => !data.media.is_empty(),
        ProfileTabKey::Files => !data.files.is_empty(),
        ProfileTabKey::Links => !data.links.is_empty(),
        ProfileTabKey::Music => !data.music.is_empty(),
        ProfileTabKey::Voice => !data.voice.is_empty(),
        // GIF 与照片共用 media 列表，按 tile 种类判断。
        ProfileTabKey::Gifs => data
            .media
            .iter()
            .any(|tile| tile.kind == ProfileMediaKind::Gif),
        _ => true,
    }
}

/// TD_PROFILE_DIALOG=secret_key|auto_delete|emoji_status|protected_content：启动截图时直接打开资料页弹层。
///
/// 解析在 `ProfileDialog::from_debug_env`（资料页页面钩子读同一个值）。
fn debug_profile_dialog() -> crate::store::profile::ProfileDialog {
    std::env::var("TD_PROFILE_DIALOG")
        .map(|value| crate::store::profile::ProfileDialog::from_debug_env(&value))
        .unwrap_or_default()
}

/// TD_PROFILE_HOURS=1：启动截图时展开营业时间。
fn debug_profile_hours() -> bool {
    std::env::var("TD_PROFILE_HOURS")
        .map(|value| matches!(value.trim(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

/// 共享媒体计数要发的 filter 路数（photo / document / url / audio / voice / animation）。
///
/// 计数请求与在飞数量共用它，避免两处各写一个 6 之后对不上（对不上就会永远转圈）。
const PROFILE_COUNT_FILTERS: usize = 6;

/// 默认构建没有示例数据：当前用户信息在 TDLib getMe 到达前是空的。
pub(crate) fn initial_profile() -> (String, String, u8) {
    #[cfg(feature = "demo")]
    {
        crate::store::mock::mock_user()
    }
    #[cfg(not(feature = "demo"))]
    {
        (String::new(), String::new(), 0)
    }
}

impl App {
    /// 不阻塞页面渲染）。
    fn request_profile_details(&mut self, data: &mut ProfileData) {
        match data.kind {
            ProfileKind::Own => {
                if let Some(id) = self.self_user_id {
                    self.queue.push(
                        "getUserFullInfo:self".to_owned(),
                        Priority::High,
                        td::get_user_full_info(id),
                    );
                    self.queue.push(
                        "getUserProfilePhotos:self".to_owned(),
                        Priority::High,
                        td::get_user_profile_photos(id, 0, 1),
                    );
                    // 动态：头像故事环 + 「动态 / 归档动态」标签。
                    //
                    // 资料页永远是一个 chat（Chat = GetChat(chatId)），自己的
                    // 主页就是「和自己的私聊」——它的 chat id 等于自己的 user id。这里
                    // 补同一个 chat id，再把两条动态请求发出去；归档动态只有自己的主页
                    // 才有。
                    let chat_id = data.chat_id.unwrap_or(id);
                    data.chat_id = Some(chat_id);
                    self.request_profile_stories(chat_id);
                    self.queue.push(
                        format!("profile_archived_stories:{chat_id}"),
                        Priority::Normal,
                        td::get_chat_archived_stories(chat_id, 0, 100),
                    );
                } else {
                    // 还没有 getMe：先问自己的 id，回复到达后再补 full info。
                    self.queue
                        .push("get_me".to_owned(), Priority::High, td::get_me());
                }
            }
            ProfileKind::User | ProfileKind::Bot | ProfileKind::Secret => {
                let id = data.id;
                // 列表里只带了 chat 标题；用户名 / 头像 / 在线状态在 user 对象上。
                // 打开资料页立刻补一次 getUser，否则在 updateUser 推来之前页面只有 ID。
                if !self.users.contains_key(&id) {
                    self.queue
                        .push(format!("getUser:{id}"), Priority::High, td::get_user(id));
                }
                self.queue.push(
                    format!("getUserFullInfo:{id}"),
                    Priority::High,
                    td::get_user_full_info(id),
                );
                self.queue.push(
                    format!("getUserProfilePhotos:{id}"),
                    Priority::High,
                    td::get_user_profile_photos(id, 0, 1),
                );
                // 共享媒体计数私聊也有：先要普通私聊 chat id（TDLib 幂等），
                // 拿到后再发计数。
                // 用 Normal 而不是 Low：资料页是用户主动打开的，计数要尽快回来；
                // Low 会被后台 getContacts / 头像下载挤到队尾。
                //
                // **秘密聊天绝不能发**（判定只问 `ProfileData::uses_private_chat`，
                // 2601-2608 的 sharedMediaChatId）：它自己的
                // chat id 打开时就有，createPrivateChat 返回的是与对端用户的普通私聊 id，
                // 会把秘密聊天资料页的共享媒体 / 阅后即焚 / 复制 JSON 全串到普通聊天上。
                if data.uses_private_chat() {
                    self.queue.push(
                        format!("createPrivateChat:{id}"),
                        Priority::Normal,
                        td::create_private_chat(id, false),
                    );
                }
                // 共同群组。秘密聊天的 `data.id` 也是对端
                // user id（user_profile），同样能查。
                if !data.is_self() {
                    let key = format!("profile_groups_in_common:{id}");
                    self.queue.push(
                        key.clone(),
                        Priority::Normal,
                        td::get_groups_in_common(id, 0, 100),
                    );
                    // 请求还在队列 / 在飞（同一个用户又打开了资料页）：先画加载行；
                    // 回包 / 失败 / 超时都会把它收敛，不会留下永久「加载中」。
                    if data.common_groups.is_empty() && self.queue.contains(&key) {
                        data.common_groups_loading = true;
                    }
                }
                // 秘密聊天：getSecretChat 拿 key_hash（加密密钥弹窗）+ 自动删除时长。
                if data.kind == ProfileKind::Secret {
                    if let Some(secret_chat_id) = data.secret_chat_id {
                        self.queue.push(
                            format!("profile_secret_chat:{id}"),
                            Priority::High,
                            td::get_secret_chat(secret_chat_id as i32),
                        );
                    }
                }
            }
            ProfileKind::Channel | ProfileKind::Group => {
                if let Some(chat_id) = data.chat_id {
                    // getChat 拿标题 / 头像；简介 / 成员数走 getSupergroupFullInfo（1.8.70 没有
                    // getChatFullInfo，频道与超级群是另一条 full info 接口）
                    self.queue.push(
                        format!("getChat:{chat_id}"),
                        Priority::High,
                        td::get_chat(chat_id),
                    );
                    // 简介 / 成员数由 updateSupergroupFullInfo / updateBasicGroupFullInfo
                    // 推送（getChat 之后 TDLib 会自动带过来），不需要再单独请求。
                    // 共享媒体计数改在 open_profile 装好资料页之后再发：计数请求会把
                    // 「在飞数量」记在当前页面上，页面还没装好就发，加载行永远不会出现。
                    // 认证标识（verification_status）在 supergroup 上，chat 对象没有这些字段：
                    // 打开资料页时单独拉一次。
                    if let Some(supergroup_id) = data.supergroup_id {
                        self.queue.push(
                            format!("profile_supergroup:{supergroup_id}"),
                            Priority::High,
                            td::get_supergroup(supergroup_id),
                        );
                        // 简介 / 成员数在 supergroupFullInfo；getChat 之后的推送可能已经在
                        // 首屏同步前发过，这里显式再要一次（队列去重，不会重复）。
                        self.queue.push(
                            format!("profile_supergroup_full:{supergroup_id}"),
                            Priority::High,
                            td::get_supergroup_full_info(supergroup_id),
                        );
                    }
                    if let Some(basic_group_id) = data.basic_group_id {
                        self.queue.push(
                            format!("profile_basic_full:{basic_group_id}"),
                            Priority::High,
                            td::get_basic_group_full_info(basic_group_id),
                        );
                    }
                    // 头像故事环 + 动态 tab。
                    self.request_profile_stories(chat_id);
                    // 群组成员 tab（getChatMembers，按最近活跃）。
                    if data.kind == ProfileKind::Group {
                        self.queue.push(
                            format!("profile_members:{chat_id}"),
                            Priority::Normal,
                            // TDLib 1.8.70 没有 getChatMembers / chatMembersFilterRecent：
                            // 拉成员走 searchChatMembers（空 query 即浏览），按「所有成员」过滤。
                            td::search_chat_members(chat_id, String::new(), 50)
                                .filter(td::ChatMembersFilter::chatMembersFilterMembers),
                        );
                    }
                }
            }
        }
    }

    /// 资料页当前要展示的 custom emoji（会员 emoji 状态 / 机构认证图标）按需拉贴纸文件。
    ///
    /// TDLib 只给 `custom_emoji_id`，要画出来还得 `getCustomEmojiStickers` + `downloadFile`；
    /// `updateUser` / `getUserFullInfo` 到达后 emoji id 可能变化，所以在每次刷新后重入。
    pub(super) fn ensure_profile_custom_emojis(&mut self) {
        let ids: Vec<i64> = self
            .profile_page
            .as_ref()
            .map(|data| {
                [
                    data.verify_emoji,
                    data.emoji_status,
                    data.profile_background_emoji,
                ]
                .into_iter()
                .flatten()
                .collect()
            })
            .unwrap_or_default();
        self.ensure_custom_emojis(ids);
    }

    /// 资料页动态：头像故事环状态 + 动态 tab 列表（频道/群组/私聊共用）。
    pub(super) fn request_profile_stories(&mut self, chat_id: i64) {
        self.queue.push(
            format!("profile_active_stories:{chat_id}"),
            Priority::Normal,
            td::get_chat_active_stories(chat_id),
        );
        self.queue.push(
            format!("profile_posted_stories:{chat_id}"),
            Priority::Normal,
            td::get_chat_posted_to_chat_page_stories(chat_id, 0, 100),
        );
    }

    /// 私聊 chat id 回来后的资料页请求（createPrivateChat 的回复触发）。
    pub(super) fn request_profile_private_details(&mut self, chat_id: i64) {
        self.request_profile_stories(chat_id);
    }

    /// userFullInfo.personal_chat_id 对应的个人频道卡片数据（getChat，随后再取 supergroup 计数）。
    pub(super) fn request_profile_personal_chat(&mut self, personal_chat_id: i64) {
        self.queue.push(
            format!("profile_personal_chat:{personal_chat_id}"),
            Priority::Normal,
            td::get_chat(personal_chat_id),
        );
    }

    /// getMe 晚到时，给已经打开的自资料页补自己的私聊 chat id，并补发动态 / 归档动态请求。
    ///
    /// `for_self` 在 self id 未知时 chat_id 是 None，那时动态请求发不出去；
    /// 而 Own 的标签栏固定有「动态 / 归档动态」，不补这一下会留下两个空标签，
    /// 直到用户重新进一次资料页。
    pub(super) fn request_own_profile_media(&mut self) {
        let Some(chat_id) = self
            .profile_page
            .as_ref()
            .filter(|data| data.kind == ProfileKind::Own)
            .map(|data| self.self_user_id.unwrap_or(data.id))
            .filter(|id| *id > 0)
        else {
            return;
        };
        if let Some(data) = self.profile_page.as_mut() {
            if data.chat_id.is_none() {
                data.chat_id = Some(chat_id);
            }
        }
        self.request_profile_stories(chat_id);
        self.queue.push(
            format!("profile_archived_stories:{chat_id}"),
            Priority::Normal,
            td::get_chat_archived_stories(chat_id, 0, 100),
        );
    }

    pub(super) fn request_profile_emoji_statuses(&mut self) {
        if self.emoji_status_choices_requested {
            return;
        }
        self.emoji_status_choices_requested = true;
        self.queue.push(
            "emoji_status_recent".to_owned(),
            Priority::Normal,
            td::get_recent_emoji_statuses(),
        );
        self.queue.push(
            "emoji_status_choices".to_owned(),
            Priority::Normal,
            td::get_default_emoji_statuses(),
        );
        self.queue.push(
            "emoji_status_themed".to_owned(),
            Priority::Normal,
            td::get_themed_emoji_statuses(),
        );
    }

    pub(super) fn set_profile_emoji_status(&mut self, custom_emoji_id: Option<i64>) {
        if self.emoji_status_pending.is_some() {
            return;
        }
        let target = custom_emoji_id.filter(|id| *id > 0);
        let previous = self
            .profile_page
            .as_ref()
            .and_then(|data| data.emoji_status);
        let generation = self.custom_emoji_generation();
        let key = format!("set_emoji_status:{generation}:{}", target.unwrap_or(0));
        let status = target.map(|id| td::EmojiStatus::emojiStatus {
            r#type: td::EmojiStatusType::emojiStatusTypeCustomEmoji {
                custom_emoji_id: id,
            },
            expiration_date: 0,
        });
        // 清除状态时JSON 兼容路径 传 emoji_status: null；声明层用省略该字段表达同一个可空语义。
        let mut request = td::set_emoji_status();
        if let Some(status) = status {
            request = request.emoji_status(status);
        }
        let pushed = self.queue.push(key.clone(), Priority::Normal, request);
        if !pushed {
            return;
        }
        self.emoji_status_pending = Some((key, previous, target));
        if let Some(data) = self.profile_page.as_mut() {
            data.emoji_status = target;
        }
        self.profile_dialog = crate::store::profile::ProfileDialog::None;
    }

    /// 「更多」菜单：发起秘密聊天。
    ///
    /// `createNewSecretChat` 的回复是 chatTypeSecret 的 chat 对象，走 `p0_create_secret:`
    /// 的既有回包分支（chat_actions_ext）落库并打开聊天；这里先收起资料页。
    pub(crate) fn start_profile_secret_chat(&mut self, user_id: i64) {
        self.close_profile();
        self.create_secret_chat(user_id);
        crate::ui::components::toast::info("正在创建加密对话…");
    }

    /// 「更多」菜单：保护内容开关。
    pub(crate) fn toggle_profile_protected_content(&mut self, has_protected: bool) {
        let Some(chat_id) = self.profile_page.as_ref().and_then(|data| data.chat_id) else {
            return;
        };
        self.queue.push(
            format!("profile_protected:{chat_id}"),
            Priority::Normal,
            td::toggle_chat_has_protected_content(chat_id, has_protected),
        );
        // 开关是幂等原子操作：先本地生效，失败由通用错误分支 toast。
        if let Some(data) = self.profile_page.as_mut() {
            data.protected_content = has_protected;
        }
        crate::ui::components::toast::success(if has_protected {
            crate::i18n::tr("DisableSharingToastDisabled", "已禁止分享")
        } else {
            crate::i18n::tr("DisableSharingToastEnabled", "已允许分享")
        });
    }

    /// 「更多」菜单：屏蔽 / 解除屏蔽用户。
    pub(crate) fn toggle_profile_block(&mut self, user_id: i64, blocked: bool) {
        let mut request =
            td::set_message_sender_block_list(td::MessageSender::messageSenderUser { user_id });
        if blocked {
            request = request.block_list(td::BlockList::blockListMain);
        }
        self.queue.push(
            format!("profile_block:{user_id}:{blocked}"),
            Priority::Normal,
            request,
        );
        if let Some(data) = self.profile_page.as_mut() {
            data.blocked = blocked;
        }
        crate::ui::components::toast::success(if blocked {
            "已屏蔽该用户"
        } else {
            "已解除屏蔽"
        });
    }

    /// 「更多」菜单：保存联系人改名（→ 覆盖通讯录名）。
    pub(crate) fn save_profile_contact(&mut self, user_id: i64, first_name: &str, last_name: &str) {
        let phone = self
            .profile_page
            .as_ref()
            .and_then(|data| data.phone.clone())
            .unwrap_or_default();
        let contact = td::ImportedContact::importedContact {
            phone_number: phone,
            first_name: first_name.to_owned(),
            last_name: last_name.to_owned(),
            note: None,
        };
        self.queue.push(
            format!("profile_add_contact:{user_id}"),
            Priority::Normal,
            td::add_contact(user_id, contact, false),
        );
        if let Some(data) = self.profile_page.as_mut() {
            data.is_contact = true;
            let name = format!("{} {}", first_name.trim(), last_name.trim())
                .trim()
                .to_owned();
            if !name.is_empty() {
                data.title = name;
            }
            profile_store::rebuild_tabs(data);
        }
        crate::ui::components::toast::success("已更新联系人");
    }

    /// 「更多」菜单：删除联系人。
    pub(crate) fn delete_profile_contact(&mut self, user_id: i64) {
        self.queue.push(
            format!("profile_remove_contact:{user_id}"),
            Priority::Normal,
            td::remove_contacts(vec![user_id]),
        );
        if let Some(data) = self.profile_page.as_mut() {
            data.is_contact = false;
        }
        crate::ui::components::toast::success("已删除联系人");
    }

    /// 「更多」菜单：开发者「复制原始 JSON」（UI 只给种类，这里映射成 TDLib 对象）。
    pub(crate) fn copy_profile_json(&mut self, kind: ProfileCopyJsonKind) {
        let Some(data) = self.profile_page.as_ref() else {
            return;
        };
        let target = match kind {
            ProfileCopyJsonKind::Chat => data.chat_id.map(CopyJsonTarget::Chat),
            ProfileCopyJsonKind::User => Some(CopyJsonTarget::User(data.id)),
            ProfileCopyJsonKind::UserFull => Some(CopyJsonTarget::UserFull(data.id)),
        };
        match target {
            Some(target) => self.request_copy_json(target),
            None => crate::ui::components::toast::warning("还没有私聊会话，无法复制 chat JSON"),
        }
    }

    /// 设置秘密聊天自动删除消息时长。
    pub(super) fn set_profile_auto_delete(&mut self, seconds: u32) {
        let Some(chat_id) = self.profile_page.as_ref().and_then(|data| data.chat_id) else {
            return;
        };
        self.queue.push(
            format!("set_auto_delete:{chat_id}"),
            Priority::Normal,
            td::set_chat_message_auto_delete_time(chat_id, seconds as i32),
        );
        if let Some(data) = self.profile_page.as_mut() {
            data.auto_delete_seconds = seconds;
        }
        self.profile_dialog = crate::store::profile::ProfileDialog::None;
        crate::ui::components::toast::success("已更新自动删除消息时长");
    }

    /// 回复里的 chat_id 是否属于当前打开的资料页。
    ///
    /// 频道 / 群组打开时就有 chat_id；私聊（联系人列表进入）要等 createPrivateChat
    /// 回复才有，中间挂在 `profile_media_chat` 上，所以两种都算命中。
    /// 不这样做，联系人的私聊资料页连计数回来了都写不进去。
    pub(super) fn profile_matches_chat(&self, chat_id: i64) -> bool {
        self.profile_page
            .as_ref()
            .map(|data| data.chat_id == Some(chat_id) || self.profile_media_chat == Some(chat_id))
            .unwrap_or(false)
    }

    /// 成员 tab：users 表更新后按已拉到的 user id 重建行。
    pub(super) fn rebuild_profile_members(&mut self) {
        let users = &self.users;
        if let Some(data) = self.profile_page.as_mut() {
            data.members = profile_store::rebuild_member_rows(data, users);
        }
    }
    /// 资料页标签计数：6 路并发 `searchChatMessages(limit=1).total_count`。
    ///
    /// 频道 / 群组的共享媒体、文件、链接、音乐、语音、GIF 标签只能靠服务端
    /// 计数（本地没有消息），所以打开资料页时按 6 种 filter 并发问一遍。
    ///
    /// **为什么不是 `getChatMessageCount`**（真实账号 TDLib 1.8.70 实际）：
    /// 它要求 `topic_id` 是真实话题，普通会话传 `messageTopicThread(0)` 直接
    /// 400 "Chat doesn't have threads"、`messageTopicSavedMessages` 同样报错，
    /// 6 路全部失败 → tab_counts 永远是 0 → 标签一个都不出现 → 共享媒体内容请求
    /// 也从不发出，页面只剩 hero + 信息卡，看起来就是「资料页加载不出来」。
    /// `searchChatMessages` 省略 `topic_id` 可用，且回复里带 `total_count`，
    /// limit=1 只要计数不要内容（GetChatMessageCounts 语义）。
    /// key 保持 `count:{chat_id}:{key}`，回复按它写回 `tab_counts`。
    pub(super) fn request_profile_counts(&mut self, chat_id: i64) {
        let filters: [(&str, td::SearchMessagesFilter); PROFILE_COUNT_FILTERS] = [
            (
                "photo",
                td::SearchMessagesFilter::searchMessagesFilterPhotoAndVideo,
            ),
            (
                "document",
                td::SearchMessagesFilter::searchMessagesFilterDocument,
            ),
            ("url", td::SearchMessagesFilter::searchMessagesFilterUrl),
            ("audio", td::SearchMessagesFilter::searchMessagesFilterAudio),
            (
                "voice",
                td::SearchMessagesFilter::searchMessagesFilterVoiceNote,
            ),
            (
                "animation",
                td::SearchMessagesFilter::searchMessagesFilterAnimation,
            ),
        ];
        let mut sent = 0u8;
        for (key, filter) in filters {
            let pushed = self.queue.push(
                format!("count:{chat_id}:{key}"),
                Priority::Normal,
                td::search_chat_messages(chat_id, String::new(), 0, 0, 1)
                    // 不传 topic_id：普通会话没有话题，传了就是 400（实际）。
                    .filter(filter),
            );
            if pushed {
                sent += 1;
            }
        }
        if sent == 0 {
            return;
        }
        // 页面已经开着（私聊从 createPrivateChat 回来才拿到 chat id）：
        // 记下真的发出去几路，标签栏为空时 UI 画加载行；每回一路减一。
        if let Some(data) = self.profile_page.as_mut() {
            if data.chat_id == Some(chat_id) || self.profile_media_chat == Some(chat_id) {
                data.counts_waiting = sent;
            }
        }
    }

    /// 自己的头像变化：TDLib 下载完成后复制进账户目录，下次启动无需 getMe 也能显示。
    pub(super) fn adopt_self_photo(&mut self, photo: Option<AvatarPhoto>) {
        let account_id = self.accounts.active_id().to_owned();
        let previous_file = self
            .self_photo
            .as_ref()
            .map(|item| item.file_id)
            .unwrap_or(0);
        let Some(photo) = photo else {
            self.self_photo = None;
            if let Err(error) = self.accounts.set_avatar(&account_id, None) {
                eprintln!("[accounts] 清除头像缓存失败: {error}");
            }
            return;
        };
        let mut photo = photo;
        let same_file = photo.file_id != 0 && photo.file_id == previous_file;
        let cached_path = self
            .accounts
            .avatar_path(&account_id)
            .filter(|path| path.exists());
        // 同一个头像再次下发时，TDLib 的 local_path 可能还没填；保留上次落盘的副本，
        // 避免界面先闪成首字母再等一次下载。
        if same_file && photo.local_path.is_none() {
            if let Some(path) = cached_path.clone() {
                photo.local_path = Some(path);
            }
        }
        let local = photo.local_path.clone();
        self.self_photo = Some(photo);
        if !same_file || cached_path.is_none() {
            if let Some(path) = local {
                self.cache_self_avatar(&path);
            }
        }
    }

    fn cache_self_avatar(&mut self, source: &std::path::Path) {
        if self.mock {
            return;
        }
        let account_id = self.accounts.active_id().to_owned();
        let Some(dir) = self.accounts.account_dir(&account_id) else {
            return;
        };
        if let Err(error) = std::fs::create_dir_all(&dir) {
            eprintln!("[accounts] 创建账户目录失败: {error}");
            return;
        }
        let dest = dir.join("avatar.jpg");
        if source == dest {
            return;
        }
        match std::fs::copy(source, &dest) {
            Ok(_) => {
                if let Some(photo) = self.self_photo.as_mut() {
                    photo.local_path = Some(dest);
                }
                if let Err(error) = self
                    .accounts
                    .set_avatar(&account_id, Some("avatar.jpg".to_owned()))
                {
                    eprintln!("[accounts] 保存头像文件名失败: {error}");
                }
            }
            Err(error) => eprintln!("[accounts] 缓存头像失败: {error}"),
        }
    }

    /// updateFile / file 回复：如果正是自己的头像文件，下载完成后落一份到账户目录。
    pub(super) fn note_self_avatar_file(&mut self, file: &Value) {
        let file_id = file.get("id").and_then(Value::as_i64).unwrap_or(0) as i32;
        if file_id == 0 {
            return;
        }
        if self.self_photo.as_ref().map(|photo| photo.file_id) != Some(file_id) {
            return;
        }
        if !crate::store::models::file_downloaded(file) {
            return;
        }
        let Some(path) = file.pointer("/local/path").and_then(Value::as_str) else {
            return;
        };
        if path.is_empty() {
            return;
        }
        self.cache_self_avatar(std::path::Path::new(path));
    }

    pub(super) fn sync_active_account_profile(&mut self, info: &UserInfo) {
        let account_id = self.accounts.active_id().to_owned();
        let phone = info.phone.clone().unwrap_or_default();
        if let Err(error) = self.accounts.update_profile(
            &account_id,
            Some(info.id),
            &info.first_name,
            &info.last_name,
            info.username.as_deref().unwrap_or_default(),
            &phone,
            info.id.rem_euclid(8) as u8,
        ) {
            eprintln!("[accounts] 更新账户资料失败: {error}");
        }
    }

    /// 调试：TD_GROUP_EDIT=first[-group|-channel]|<chat_id> 启动即打开群 / 频道编辑页（截图用）。
    pub(super) fn open_debug_group_edit(&mut self, value: &str) -> bool {
        let chat_id = if let Some(kind) = value.strip_prefix("first") {
            let kind = kind.strip_prefix('-').unwrap_or_default();
            self.chats
                .sorted()
                .into_iter()
                .find(|chat| match kind {
                    "" => {
                        matches!(
                            chat.kind,
                            crate::store::models::ChatKind::Group
                                | crate::store::models::ChatKind::Channel
                        )
                    }
                    "channel" => chat.kind == crate::store::models::ChatKind::Channel,
                    "group" | "supergroup" => chat.kind == crate::store::models::ChatKind::Group,
                    _ => false,
                })
                .map(|chat| chat.id)
        } else if let Ok(id) = value.trim().parse::<i64>() {
            self.chats
                .sorted()
                .into_iter()
                .find(|chat| chat.id == id || chat.user_id == Some(id))
                .map(|chat| chat.id)
        } else {
            None
        };
        if let Some(chat_id) = chat_id {
            self.open_group_edit(chat_id);
            true
        } else {
            false
        }
    }

    /// 按 TD_PROFILE 的值打开资料页：self = 自己，数字 = 会话 id / 联系人 id。
    pub(super) fn open_debug_profile(&mut self, value: &str) {
        // TD_PROFILE=first|first-channel|first-user|first-bot|first-group：截图时打开列表里第一个匹配会话的资料页。
        if let Some(kind) = value.strip_prefix("first").map(str::trim) {
            let kind = kind.strip_prefix('-').unwrap_or_default();
            let target = self
                .chats
                .sorted()
                .into_iter()
                .find(|chat| match kind {
                    "" => true,
                    "channel" => chat.kind == crate::store::models::ChatKind::Channel,
                    "user" | "private" => chat.kind == crate::store::models::ChatKind::Private,
                    "bot" => chat.kind == crate::store::models::ChatKind::Bot,
                    "group" => chat.kind == crate::store::models::ChatKind::Group,
                    _ => false,
                })
                .cloned();
            if let Some(item) = target {
                self.debug_profile = None;
                self.open_profile(profile_store::for_chat(&item));
            }
            return;
        }
        if value.eq_ignore_ascii_case("self") {
            let photo = self.self_photo.clone();
            self.debug_profile = None;
            self.open_profile(profile_store::for_self(
                &self.profile,
                photo,
                self.self_user_id,
            ));
            return;
        }
        let Ok(id) = value.parse::<i64>() else {
            return;
        };
        let data = self
            .chats
            .sorted()
            .into_iter()
            .find(|c| c.id == id || c.user_id == Some(id))
            .cloned()
            .map(|c| profile_store::for_chat(&c))
            .or_else(|| {
                self.contacts
                    .iter()
                    .find(|c| c.id == id)
                    .map(profile_store::for_contact)
            });
        if let Some(data) = data {
            self.debug_profile = None;
            self.open_profile(data);
        }
    }

    /// getMe / 设置页 getMe 到达后，把已打开的自资料页同步成最新身份。
    ///
    /// 自资料页的 id 在 getMe 之前是占位值；名称 / 用户名 / 头像 / 手机号也来自
    /// 账户注册表与 user 对象，重新进入页面不一定会再触发一次打开流程。
    pub(super) fn sync_own_profile_page(&mut self) {
        let Some(data) = self.profile_page.as_mut() else {
            return;
        };
        if data.kind != ProfileKind::Own {
            return;
        }
        if let Some(id) = self.self_user_id {
            data.id = id;
        }
        let name = self.profile.0.trim();
        if !name.is_empty() {
            data.title = name.to_owned();
        }
        let username = self.profile.1.trim().trim_start_matches('@').to_owned();
        data.username = (!username.is_empty()).then_some(username);
        if self.self_photo.is_some() {
            data.photo = self.self_photo.clone();
        }
        if data.phone.is_none() {
            let phone = self.settings.profile.phone.trim();
            if !phone.is_empty() {
                data.phone = Some(phone.to_owned());
            }
        }
    }

    // ── 资料页：打开 / 返回 / 关闭 ──

    /// 关闭资料页（回聊天）。
    ///
    /// 所有「离开资料页」的路径都走这里，调用点不各写一次 `profile_page = None`：
    /// 少写一处的表现就是聊天已经切走、右栏还挂着上一页资料，看着像浮层盖在聊天上。
    pub(crate) fn close_profile(&mut self) {
        self.profile_page = None;
        self.profile_backstack.clear();
        self.profile_root_tab = false;
    }

    /// 资料页返回：栈里有上一页就弹回来，没有才关掉回聊天。
    ///
    /// ProfilePage 是 detail 帧里的一页，在资料页里再点进别人的资料页
    /// 是压栈（`NavigationService.Navigate`），返回是 `GoBack` 回上一页而不是回聊天。
    pub(crate) fn back_profile(&mut self) -> bool {
        match self.profile_backstack.pop() {
            Some(previous) => {
                self.profile_page = Some(previous);
                self.profile_tab = 0;
                self.profile_media_chat = self.profile_page.as_ref().and_then(|data| data.chat_id);
                // 弹回来的页面按需重取当前标签内容（数据仍在 store 上，命中时不发请求）。
                self.request_profile_media_for_active_tab();
                true
            }
            None => {
                self.close_profile();
                false
            }
        }
    }

    /// 自绘标题栏（替代 Windows 原生标题栏）：打开资料页。
    pub(crate) fn open_profile(&mut self, mut data: ProfileData) {
        // 已经开着资料页 = 从资料页里再点进另一份资料（成员 / 消息发送者 / 故事）：
        // 先把上一页压栈，返回时回到它。同一个人的资料重复点不压栈，否则返回原地打转。
        if let Some(current) = self.profile_page.take() {
            if current.id != data.id {
                self.profile_backstack.push(current);
            }
        }
        // 打开资料页立刻排真实数据请求（getUserFullInfo / 头像 / getChat）；
        // 页面先用列表里已有的字段渲染，数据到了原地刷新。
        // 先吃一遍 users 缓存：getUser 回来之前也不至于只剩 ID。
        if matches!(
            data.kind,
            ProfileKind::User | ProfileKind::Bot | ProfileKind::Secret
        ) {
            if let Some(info) = self.users.get(&data.id).cloned() {
                profile_store::apply_user(&mut data, &info);
            }
        }
        let chat_mode = data.is_chat_mode();
        // 打开时就发共享媒体计数的页面：频道 / 群组与**秘密聊天**——秘密聊天自己的
        // chat id 在 for_chat 时就有，不依赖任何创建；把它排除掉的表现是秘密聊天的
        // 共享媒体标签永远不出现（计数是标签出现的唯一前提）。
        let counts_on_open = chat_mode || data.kind == ProfileKind::Secret;
        // 成员状态（是否已加入）：资料页的「加入 / 打开频道」按钮、底栏同源。
        // ProfileData 里的 joined 只是列表投影的默认值，这里用真实 chatMemberStatus 覆盖。
        if chat_mode {
            let status = data
                .supergroup_id
                .and_then(|id| self.membership.supergroup(id).map(|info| info.status))
                .or_else(|| {
                    data.basic_group_id
                        .and_then(|id| self.membership.basic_group(id).map(|info| info.status))
                });
            if let Some(status) = status {
                if !matches!(status, crate::store::membership::MemberStatus::Unknown) {
                    data.joined = status.is_member();
                }
            }
            // 改信息权限：把成员身份缓存先投影进去（admin / creator 的
            // rights.can_change_info 要等 getSupergroup 回包才完整，见 apply_member_status）。
            // 判定只看 ProfileData::can_edit_chat_info，页面不许自己拼条件。
            self.sync_profile_chat_rights(&mut data);
            // 缓存里没有（第一次进这个频道）：补一次 getSupergroup / getBasicGroup。
            if let Some(chat_id) = data.chat_id {
                self.request_membership(chat_id);
            }
        }
        // 资料页内容末尾的社区入口卡片：先登记社区 full info 需求，由 community_frame
        // 每帧取走并发 `getCommunityFullInfo`（名称 / 「N 个聊天」来自社区缓存）。
        if data.community_id > 0 {
            crate::store::community::want(data.community_id);
        }
        self.request_profile_details(&mut data);
        // 钱包大卡的法币估值要 Gram→USD 汇率：资料页不经过设置页，自己补一次请求
        // （第一次打开自己的资料时 settings 里还是 0；回包走 apply_option 写回 settings）。
        if data.kind == ProfileKind::Own && self.settings.wallet_extra.revenue_usd_rate <= 0.0 {
            self.request_gram_usd_rate();
        }
        self.profile_media_chat = data.chat_id;
        self.profile_page = Some(data);
        self.profile_tab = 0;
        // 共享媒体计数：频道 / 群组 / 秘密聊天打开时就有自己的 chat id，装好页面后
        // 直接发（普通私聊的 chat id 来自 createPrivateChat 的回复，见 updates.rs；
        // 自己（Own）没有共享媒体标签）。
        // 先装页面再发请求，`request_profile_counts` 才能把「计数在飞」记到这一页上，
        // 标签栏为空时页面才画得出加载行。
        if counts_on_open {
            if let Some(chat_id) = self.profile_page.as_ref().and_then(|data| data.chat_id) {
                self.request_profile_counts(chat_id);
            }
        }
        // 弹层 / 展开态 / 播放态是纯 UI 状态：每次打开资料页重置。
        // TD_PROFILE_DIALOG / TD_PROFILE_HOURS 调试钩子在重开资料页时也要生效（截图用）。
        self.profile_dialog = debug_profile_dialog();
        self.profile_hours_expanded = debug_profile_hours();
        self.profile_music_playing = false;
        // 会员 emoji 状态 / 机构认证图标：TDLib 只给 custom_emoji_id，按需拉贴纸文件。
        self.ensure_profile_custom_emojis();
        // 共享媒体标签懒加载：先要当前标签（私聊要等 createPrivateChat 回来才有 chat id）。
        self.request_profile_media_for_active_tab();
    }

    /// 把成员身份缓存（store::membership）投影成资料页的权限位。
    ///
    /// 数据来源与底栏「加入 / 静音」完全同源（`getSupergroup` / `getBasicGroup` /
    /// `updateSupergroup`），所以那边拿到新 status 后资料页这边每帧再投影一次即可，
    /// 不需要额外的 TDLib 请求。只覆盖在飞期间迟到的 creator / administrator 身份：
    /// 单靠列表投影（`for_chat`）时 member_status 是 Unknown，编辑入口不渲染。
    pub(super) fn sync_profile_chat_rights(&self, data: &mut ProfileData) {
        use crate::store::profile::ProfileMemberStatus;
        if !data.is_chat_mode() {
            return;
        }
        let status = data
            .supergroup_id
            .and_then(|id| self.membership.supergroup(id).map(|info| info.status))
            .or_else(|| {
                data.basic_group_id
                    .and_then(|id| self.membership.basic_group(id).map(|info| info.status))
            });
        // chat 对象上的默认成员权限（permissions/can_change_info）是普通群管理员
        // 唯一能拿到的「可改资料」信号：basicGroup 没有 rights 字段。数据来自
        // ChatItem.can_change_info（store::chats 解析 + updateChatPermissions 刷新）。
        if let Some(chat_id) = data.chat_id {
            if let Some(item) = self.chats.get(chat_id) {
                data.chat_rights.chat_permissions_can_change_info = item.can_change_info;
            }
        }
        let Some(status) = status else {
            return;
        };
        let projected = ProfileMemberStatus::from_membership(status);
        if matches!(projected, ProfileMemberStatus::Unknown) {
            return;
        }
        // status 是权威值（supergroup / basicGroup 对象）；supergroup 回包里已经
        // 带着 rights / permissions 时不被这里覆盖成默认值。
        if data.chat_rights.member_status == ProfileMemberStatus::Unknown {
            data.chat_rights.member_status = projected;
        }
        // 创建者一定可改信息；管理员等 supergroup 回包。
        if matches!(projected, ProfileMemberStatus::Creator) {
            data.chat_rights.admin_rights_can_change_info = true;
        }
    }

    /// 资料页礼物：`getReceivedGifts`（参数）。
    ///
    /// 别人的资料页只拉「保存到资料页」的礼物（exclude_unsaved = true）；自己的资料页连隐藏
    /// 礼物一起拉（exclude_unsaved = false，见 ProfileData::shows_hidden_gifts），否则自己隐藏
    /// 掉的礼物在自己的主页上永远看不到（礼物 tab 同样默认把隐藏礼物列出来）。
    /// 一次 limit 100（不分页）；请求在飞 / 已加载时不重复发；收藏夹列表懒加载一次。
    pub(super) fn request_profile_gifts(&mut self) {
        let Some(data) = self.profile_page.as_ref() else {
            return;
        };
        if data.gifts_loaded || data.gifts_loading {
            return;
        }
        let Some(owner) = self.gift_owner_sender(data) else {
            return;
        };
        let owner_key = self.gift_owner_key(data);
        let collection_id = data.gift_collection_id;
        let exclude_unsaved = !data.shows_hidden_gifts();
        let need_collections = data.gift_collections.is_empty();
        if let Some(page) = self.profile_page.as_mut() {
            page.gifts_loading = true;
        }
        self.queue.push(
            format!("profile_gifts:{owner_key}:{collection_id}"),
            Priority::Normal,
            td::get_received_gifts(
                String::new(),
                owner.clone(),
                collection_id,
                exclude_unsaved,
                false,
                false,
                false,
                false,
                false,
                false,
                false,
                false,
                String::new(),
                100,
            ),
        );
        if need_collections {
            self.queue.push(
                format!("profile_gift_collections:{owner_key}"),
                Priority::Low,
                td::get_gift_collections(owner),
            );
        }
    }

    /// 切礼物收藏夹（顶部胶囊）：清空当前列表并按新 collection_id 重新拉。
    pub(crate) fn select_profile_gift_collection(&mut self, collection_id: i32) {
        let Some(data) = self.profile_page.as_mut() else {
            return;
        };
        if data.gift_collection_id == collection_id {
            return;
        }
        data.gift_collection_id = collection_id;
        data.gifts.clear();
        data.gifts_loaded = false;
        data.gifts_loading = false;
        self.request_profile_gifts();
    }

    /// `getReceivedGifts` 回包：只写回仍然打开着的同一持有者。
    pub(super) fn on_profile_gifts(&mut self, owner_key: &str, update: &Value) {
        let same_owner = self
            .profile_page
            .as_ref()
            .map(|data| self.gift_owner_key(data) == owner_key)
            .unwrap_or(false);
        if !same_owner {
            return;
        }
        let gifts = profile_store::gifts_from_json(update);
        let file_ids = profile_store::gift_file_ids_of(&gifts);
        if let Some(data) = self.profile_page.as_mut() {
            data.gifts = gifts;
            data.gifts_loaded = true;
            data.gifts_loading = false;
            if let Some(count) = crate::store::models::int_field(update, "total_count") {
                data.gift_count = count.max(0).min(i32::MAX as i64) as i32;
            }
        }
        self.ensure_gift_downloads(file_ids);
        // 发送者 / 所有者不在 users / chats 缓存里时补 getUser / getChat，回包后重新解析。
        self.refresh_profile_gift_parties();
    }

    /// 用 users / chats 缓存解析礼物里的 MessageSender；未命中的用户/频道排队补拉。
    pub(super) fn refresh_profile_gift_parties(&mut self) {
        let Some(mut data) = self.profile_page.take() else {
            return;
        };
        let mut unresolved = Vec::new();
        for gift in &mut data.gifts {
            gift.sender = gift
                .sender_peer
                .and_then(|peer| self.gift_party(peer))
                .or_else(|| {
                    if let Some(peer) = gift.sender_peer {
                        unresolved.push(peer);
                    }
                    None
                });
            if let GiftKind::Upgraded(upgraded) = &mut gift.kind {
                upgraded.owner = upgraded
                    .owner_peer
                    .and_then(|peer| self.gift_party(peer))
                    .or_else(|| {
                        if let Some(peer) = upgraded.owner_peer {
                            unresolved.push(peer);
                        }
                        None
                    });
                upgraded.original_sender = upgraded
                    .original_sender_peer
                    .and_then(|peer| self.gift_party(peer))
                    .or_else(|| {
                        if let Some(peer) = upgraded.original_sender_peer {
                            unresolved.push(peer);
                        }
                        None
                    });
            }
        }
        self.profile_page = Some(data);
        unresolved.sort_unstable_by_key(|peer| match peer {
            GiftPeer::User(id) => (0, *id),
            GiftPeer::Chat(id) => (1, *id),
        });
        unresolved.dedup();
        for peer in unresolved {
            if !self.requested_gift_peers.insert(peer) {
                continue;
            }
            let _ = match peer {
                GiftPeer::User(id) => self.queue.push(
                    format!("gift_peer_user:{id}"),
                    Priority::Low,
                    td::get_user(id),
                ),
                GiftPeer::Chat(id) => self.queue.push(
                    format!("gift_peer_chat:{id}"),
                    Priority::Low,
                    td::get_chat(id),
                ),
            };
        }
    }

    /// `getGiftCollections` 回包。
    pub(super) fn on_profile_gift_collections(&mut self, owner_key: &str, update: &Value) {
        let same_owner = self
            .profile_page
            .as_ref()
            .map(|data| self.gift_owner_key(data) == owner_key)
            .unwrap_or(false);
        if !same_owner {
            return;
        }
        if let Some(data) = self.profile_page.as_mut() {
            profile_store::apply_gift_collections(data, update);
        }
    }

    /// 礼物贴纸下载：按 file id 排队（缩略图优先），去重表保证每个 id 只发一次。
    pub(super) fn ensure_gift_downloads(&mut self, file_ids: Vec<i32>) {
        for file_id in file_ids {
            if file_id <= 0 || !self.requested_gift_files.insert(file_id) {
                continue;
            }
            self.queue.push(
                format!("gift_file:{file_id}"),
                Priority::Normal,
                td::download_file(file_id, 16, 0, 0, false),
            );
        }
    }

    fn gift_party(&self, peer: GiftPeer) -> Option<GiftParty> {
        match peer {
            GiftPeer::User(id) => self.users.get(&id).map(|user| GiftParty {
                name: user.display(),
                photo: user.photo.clone(),
                accent: user.accent,
                deleted: user.deleted,
            }),
            GiftPeer::Chat(id) => self.chats.get(id).map(|chat| GiftParty {
                name: chat.title.clone(),
                photo: chat.photo.clone(),
                accent: chat.accent,
                deleted: chat.deleted,
            }),
        }
    }

    fn gift_owner_sender(&self, data: &ProfileData) -> Option<td::MessageSender> {
        match data.kind {
            ProfileKind::Own => {
                let id = self.self_user_id.unwrap_or(data.id);
                (id > 0).then_some(td::MessageSender::messageSenderUser { user_id: id })
            }
            ProfileKind::User | ProfileKind::Bot | ProfileKind::Secret => {
                (data.id > 0).then_some(td::MessageSender::messageSenderUser { user_id: data.id })
            }
            ProfileKind::Channel | ProfileKind::Group => data
                .chat_id
                .filter(|id| *id != 0)
                .map(|chat_id| td::MessageSender::messageSenderChat { chat_id }),
        }
    }

    fn gift_owner_key(&self, data: &ProfileData) -> String {
        match data.kind {
            ProfileKind::Channel | ProfileKind::Group => {
                format!("c{}", data.chat_id.unwrap_or(0))
            }
            ProfileKind::Own => {
                let id = self.self_user_id.unwrap_or(data.id);
                format!("u{id}")
            }
            _ => format!("u{}", data.id),
        }
    }

    /// 资料页共享媒体：切到某个标签时按需向服务端要内容（`searchChatMessages`）。
    ///
    /// 资料页共享内容点击分流（模板里的 @click）：音乐 → 播放列表；链接 → 外部浏览器；
    /// 媒体 / GIF / 文件 / 语音 → 「在聊天中查看」（open_chat + jump_to_message）。
    /// 媒体 / GIF 的查看器需要「按消息 id 打开任意会话媒体」的新路径，这里先统一跳消息。
    pub(crate) fn open_profile_shared_item(
        &mut self,
        ctx: &eframe::egui::Context,
        tab: ProfileTabKey,
        index: usize,
    ) {
        let target = {
            let Some(data) = self.profile_page.as_ref() else {
                return;
            };
            match tab {
                ProfileTabKey::Links => data
                    .links
                    .get(index)
                    .map(|row| (row.chat_id, row.message_id, Some(row.url.clone()))),
                // GIF 与照片共用 media 列表，页面按 kind 过滤后按下标取，这里保持同一口径。
                ProfileTabKey::Gifs => data
                    .media
                    .iter()
                    .filter(|tile| tile.kind == crate::store::profile::MediaKind::Gif)
                    .nth(index)
                    .map(|tile| (tile.chat_id, tile.message_id, None)),
                ProfileTabKey::Media => data
                    .media
                    .get(index)
                    .map(|tile| (tile.chat_id, tile.message_id, None)),
                ProfileTabKey::Files => data
                    .files
                    .get(index)
                    .map(|row| (row.chat_id, row.message_id, None)),
                ProfileTabKey::Voice => data
                    .voice
                    .get(index)
                    .map(|row| (row.chat_id, row.message_id, None)),
                _ => None,
            }
        };
        match tab {
            ProfileTabKey::Music => self.play_profile_music_item(ProfileTabKey::Music, index),
            ProfileTabKey::Links => {
                if let Some((_, _, Some(url))) = target {
                    if !url.trim().is_empty() {
                        // 共享链接里可能是 t.me / tg://：优先按内部链接跳转。
                        self.open_link(ctx, &url);
                    }
                }
            }
            _ => {
                if let Some((Some(chat_id), Some(message_id), _)) = target {
                    self.open_chat_jump_to_message(chat_id, message_id);
                }
            }
        }
    }

    /// 打开会话并跳到指定消息（路由到 chat-detail +）。
    ///
    /// 步骤（会话快照、同会话不重开、首屏定位让位、按目标拉历史）统一在 App 层跳转
    /// API 里：链接、全局搜索结果、资料页共享内容、音乐播放器共用同一条路径。
    pub(crate) fn open_chat_jump_to_message(&mut self, chat_id: i64, message_id: i64) {
        self.jump_to_message_in_chat(chat_id, message_id);
    }

    /// 成员行点击：联系人缓存里有该用户就直接开资料页；
    /// 否则提示（目前没有「按 user id 拉 full info 构造 ProfileData」的入口）。
    pub(crate) fn open_profile_by_user_id(&mut self, user_id: i64) {
        if let Some(contact) = self
            .contacts
            .iter()
            .find(|contact| contact.id == user_id)
            .cloned()
        {
            self.open_profile(crate::store::profile::for_contact(&contact));
            return;
        }
        // 不是通讯录联系人（群成员 / 消息发送者）时，用 users 缓存里的整份 user 对象
        // 拼出资料页：群聊里点头像通常走这条，不需要先等 getContacts。
        if let Some(user) = self.users.get(&user_id) {
            let contact = crate::store::models::ContactItem {
                id: user.id,
                deleted: user.deleted,
                name: user.display(),
                username: user.username.clone(),
                accent: user.accent,
                online: user.online,
                is_mutual_contact: user.is_mutual_contact,
                status: user.status_text(unix_now()),
                photo: user.photo.clone(),
            };
            self.open_profile(crate::store::profile::for_contact(&contact));
            return;
        }
        // 缓存里也没有：补一次 getUser + getUserFullInfo，回包后用户再点一次即可打开。
        let _ = self.queue.push(
            format!("sender_profile_user:{user_id}"),
            Priority::Normal,
            td::get_user(user_id),
        );
        let _ = self.queue.push(
            format!("getUserFullInfo:{user_id}"),
            Priority::High,
            td::get_user_full_info(user_id),
        );
        crate::ui::components::toast::info(crate::i18n::tr_own("该成员的资料加载中，请稍后再试"));
    }

    /// 请求体：TDLib 1.8.70 的 JSON 接口里 `sender_id` / `topic_id` 可省略，省略即
    /// 「任意发送者 / 全部话题」。已有内容、或者这个标签的第一页已经请求过
    /// （即使服务端返回空）就不重复拉，key 带 chat_id + 标签，调度器负责在飞去重。
    pub(crate) fn request_profile_media(&mut self, tab: ProfileTabKey) {
        // 资料页正文每帧都会调用这里：顺手把成员身份缓存里新到的 status 投影成
        // 资料页权限位。普通群的 basicGroup.status 只进 membership 缓存，没有 update
        // 直连资料页，靠这一次每帧投影补上（编辑入口只认 can_edit_chat_info）。
        if let Some(mut data) = self.profile_page.take() {
            self.sync_profile_chat_rights(&mut data);
            self.profile_page = Some(data);
        }
        let Some(data) = self.profile_page.as_ref() else {
            return;
        };
        // 首页只看「内容非空 / 已请求过 / 正在请求」：服务端返回空也算请求过；
        // 失败页由 `note_profile_media_failed` 标成已请求过，等用户点「重试」。
        if profile_tab_loaded(data, tab)
            || data.media_cursor.contains_key(&tab)
            || data.media_pending.contains_key(&tab)
        {
            return;
        }
        self.request_profile_media_page(tab, 0);
    }

    /// 「加载更多」：按上次回复的 `next_from_message_id` 取下一页。
    ///
    /// 一次 30 条不是终点；游标 0 表示没有更多，此时什么都不发（UI 也不画按钮）。
    pub(crate) fn request_profile_media_more(&mut self, tab: ProfileTabKey) {
        let Some(data) = self.profile_page.as_ref() else {
            return;
        };
        let Some(cursor) = data
            .media_cursor
            .get(&tab)
            .copied()
            .filter(|cursor| *cursor > 0)
        else {
            return;
        };
        if data.media_pending.contains_key(&tab) {
            return;
        }
        self.request_profile_media_page(tab, cursor);
    }

    /// 共享媒体分页请求：`from_message_id = 0` 即首页，> 0 即续页。
    fn request_profile_media_page(&mut self, tab: ProfileTabKey, from_message_id: i64) {
        let Some(data) = self.profile_page.as_ref() else {
            return;
        };
        // 同一标签只允许一页在飞（IncrementalCollection 也是单飞）：
        // 上一页没回来之前不再排新请求，否则「加载更多」哨兵每帧都能再发一条。
        if data.media_pending.contains_key(&tab) {
            return;
        }
        let Some(chat_id) = data.chat_id.or(self.profile_media_chat) else {
            return;
        };
        let Some(filter) = profile_media_filter(tab) else {
            return;
        };
        // 续页的 key 多带一个游标：同一标签翻多页不会互相顶掉在飞去重槽。
        let key = if from_message_id > 0 {
            format!("profile_media:{chat_id}:{tab:?}:{from_message_id}")
        } else {
            format!("profile_media:{chat_id}:{tab:?}")
        };
        if !self.queue.push(
            key,
            Priority::Normal,
            td::search_chat_messages(chat_id, String::new(), from_message_id, 0, 30).filter(filter),
        ) {
            return;
        }
        if let Some(data) = self.profile_page.as_mut() {
            data.media_pending.insert(tab, from_message_id);
        }
    }

    /// 「重试」按钮：清掉失败标记与游标，重新拉这个标签的首页。
    pub(crate) fn retry_profile_media(&mut self, tab: ProfileTabKey) {
        if let Some(data) = self.profile_page.as_mut() {
            data.media_cursor.remove(&tab);
            data.media_pending.remove(&tab);
            // 重新拉首页会重新追加条目：先把这一标签已有的内容清掉，避免重复项。
            match tab {
                ProfileTabKey::Media | ProfileTabKey::Gifs => data.media.clear(),
                ProfileTabKey::Files => data.files.clear(),
                ProfileTabKey::Links => data.links.clear(),
                ProfileTabKey::Music => data.music.clear(),
                ProfileTabKey::Voice => data.voice.clear(),
                _ => {}
            }
        }
        self.profile_ui.set_tab_error(tab, None);
        self.profile_ui.set_tab_loading_more(tab, false);
        self.request_profile_media(tab);
    }

    /// 共享媒体某一页失败 / 超时：收敛在飞标记；首页失败标成「已请求过」
    /// （否则 UI 每帧重入 `request_profile_media` 会重新入队），错误交给标签区的重试按钮。
    pub(super) fn note_profile_media_failed(&mut self, chat_id: i64, tab: ProfileTabKey) {
        if !self.profile_matches_chat(chat_id) {
            return;
        }
        if let Some(data) = self.profile_page.as_mut() {
            data.media_pending.remove(&tab);
            // 失败后都不能再自动续页：首页标成「已请求过」，续页按「没有更多」停下，
            // 否则哨兵下一帧又发同一条请求，变成失败重试风暴。
            data.media_cursor.insert(tab, 0);
        }
        self.profile_ui.set_tab_loading_more(tab, false);
        self.profile_ui
            .set_tab_error(tab, Some(crate::i18n::tr_own("加载失败，请重试")));
    }

    /// `counts_waiting` / `loading_more` 永远不收敛，页面就一直显示「加载中…」。
    pub(super) fn note_profile_request_timeout(&mut self, key: &str) {
        // 共同群组：超时同样要收敛加载行并给出重试（否则列表永远停在空态）。
        if let Some(rest) = key.strip_prefix("profile_groups_in_common:") {
            let target = rest.parse::<i64>().ok();
            if target == self.profile_page.as_ref().map(|data| data.id) {
                self.note_profile_common_groups_failed();
            }
            return;
        }
        if let Some(rest) = key.strip_prefix("count:") {
            let Some(chat_id) = rest.split(':').next().and_then(|id| id.parse::<i64>().ok()) else {
                return;
            };
            if !self.profile_matches_chat(chat_id) {
                return;
            }
            if let Some(data) = self.profile_page.as_mut() {
                profile_store::note_count_failed(data);
            }
            return;
        }
        let Some(rest) = key.strip_prefix("profile_media:") else {
            return;
        };
        let mut parts = rest.splitn(3, ':');
        let Some(chat_id) = parts.next().and_then(|id| id.parse::<i64>().ok()) else {
            return;
        };
        let Some(tab) = parts
            .next()
            .and_then(|name| ProfileTabKey::from_key(&name.to_ascii_lowercase()))
        else {
            return;
        };
        self.note_profile_media_failed(chat_id, tab);
    }

    /// 共同群组请求失败 / 超时：收起加载行，标签区显示错误行 + 重试。
    ///
    /// 用户既不知道是没数据还是没加载出来，也没有重试入口。
    pub(super) fn note_profile_common_groups_failed(&mut self) {
        if let Some(data) = self.profile_page.as_mut() {
            data.common_groups_loading = false;
        }
        self.profile_ui.set_tab_error(
            ProfileTabKey::Groups,
            Some(crate::i18n::tr_own("加载失败，请重试")),
        );
        eprintln!("[tdlib] 共同群组请求失败 / 超时，已给出重试入口");
    }

    /// chats 缓存更新后按服务端顺序重建共同群组列表（缺快照的 id 再排 getChat）。
    pub(super) fn rebuild_profile_common_groups(&mut self) {
        let Some(data) = self.profile_page.as_ref() else {
            return;
        };
        if data.common_group_ids.is_empty() {
            return;
        }
        let ids = data.common_group_ids.clone();
        let chats = &self.chats;
        if let Some(data) = self.profile_page.as_mut() {
            profile_store::rebuild_common_groups(data, |id| {
                chats.get(id).map(profile_store::group_row_from_chat)
            });
        }
        let missing: Vec<i64> = ids
            .iter()
            .filter(|id| self.chats.get(**id).is_none())
            .copied()
            .collect();
        for id in missing {
            self.queue.push(
                format!("profile_common_chat:{id}"),
                Priority::Normal,
                td::get_chat(id),
            );
        }
    }

    /// 资料页标签内容区的「重试」：共同群组走自己的接口，其余是共享媒体分页。
    pub(crate) fn retry_profile_tab(&mut self, tab: ProfileTabKey) {
        if tab == ProfileTabKey::Groups {
            self.retry_profile_common_groups();
        } else {
            self.retry_profile_media(tab);
        }
    }

    /// 共同群组「重试」：清掉错误行，重新要一次首页。
    fn retry_profile_common_groups(&mut self) {
        self.profile_ui.set_tab_error(ProfileTabKey::Groups, None);
        let Some(data) = self.profile_page.as_ref() else {
            return;
        };
        if data.is_self() {
            return;
        }
        let id = data.id;
        let key = format!("profile_groups_in_common:{id}");
        self.queue.push(
            key.clone(),
            Priority::Normal,
            td::get_groups_in_common(id, 0, 100),
        );
        // 队列去重命中（请求还在飞）也算已重新请求；被硬上限拒绝则保持错误行。
        if self.queue.contains(&key) {
            if let Some(data) = self.profile_page.as_mut() {
                data.common_groups_loading = true;
            }
        }
    }

    /// 从共同群组行打开某个群 / 频道的资料页（chats 缓存里没有快照时先不动）。
    pub(crate) fn open_profile_by_chat_id(&mut self, chat_id: i64) {
        let Some(item) = self.chats.get(chat_id).cloned() else {
            return;
        };
        self.open_profile(profile_store::for_chat(&item));
    }

    /// 当前选中的资料页标签 → 请求它的内容（打开资料页 / 切标签时调用）。
    pub(crate) fn request_profile_media_for_active_tab(&mut self) {
        let Some(tab) = self
            .profile_page
            .as_ref()
            .and_then(|data| data.tabs.get(self.profile_tab).map(|tab| tab.key))
        else {
            return;
        };
        self.request_profile_media(tab);
    }
}

#[cfg(test)]
mod media_lifecycle_tests {
    use super::*;
    use crate::store::models::{ChatItem, ChatKind};
    use serde_json::json;

    fn contact_profile(app: &mut App) -> i64 {
        let contact = crate::store::models::ContactItem {
            id: 42,
            deleted: false,
            name: "林晚".to_owned(),
            username: None,
            accent: 1,
            online: false,
            is_mutual_contact: false,
            status: String::new(),
            photo: None,
        };
        app.open_profile(crate::store::profile::for_contact(&contact));
        // 测试构建的资料页带示例共同群组：清掉，让列表从服务端回包开始。
        if let Some(data) = app.profile_page.as_mut() {
            data.common_groups.clear();
            data.common_group_ids.clear();
            data.common_group_count = 0;
            data.tabs.clear();
        }
        app.profile_page.as_ref().map(|data| data.id).unwrap_or(0)
    }

    #[test]
    fn common_group_failure_shows_retry_then_reloads() {
        let mut app = App::new_headless();
        let id = contact_profile(&mut app);
        assert_eq!(id, 42);
        let key = format!("profile_groups_in_common:{id}");
        let _ = app.queue.drain(0.0, 24);
        app.handle_update(json!({
            "@type": "error",
            "code": 400,
            "message": "Bad Request: network",
            "@extra": key.clone()
        }));
        let data = app.profile_page.as_ref().unwrap();
        assert!(!data.common_groups_loading, "失败要收起加载行");
        assert!(data.common_group_ids.is_empty());
        let error = app
            .profile_ui
            .tabs
            .get(&ProfileTabKey::Groups)
            .and_then(|state| state.error.clone());
        assert!(error.is_some(), "失败要显示错误行，而不是假装没有共同群组");
        // 重试：错误行清掉、重新入队、加载行回来。
        app.retry_profile_tab(ProfileTabKey::Groups);
        assert!(app
            .profile_ui
            .tabs
            .get(&ProfileTabKey::Groups)
            .and_then(|state| state.error.clone())
            .is_none());
        assert!(app.queue.contains(&key));
        assert!(app.profile_page.as_ref().unwrap().common_groups_loading);
    }

    #[test]
    fn common_group_reply_fills_rows_from_chat_cache() {
        let mut app = App::new_headless();
        let id = contact_profile(&mut app);
        // 群快照已经由 updateNewChat / 前面的 getChat 写进 chats 缓存。
        app.chats.insert(ChatItem {
            id: -2001,
            title: "设计组".to_owned(),
            kind: ChatKind::Group,
            accent: 4,
            ..Default::default()
        });
        let _ = app.queue.drain(0.0, 24);
        app.handle_update(json!({
            "@type": "chats",
            "total_count": 1,
            "chat_ids": [-2001],
            "@extra": format!("profile_groups_in_common:{id}")
        }));
        let data = app.profile_page.as_ref().unwrap();
        assert_eq!(data.common_groups.len(), 1);
        assert_eq!(data.common_groups[0].title, "设计组");
        assert_eq!(data.common_groups[0].chat_id, Some(-2001));
        assert!(!data.common_groups_loading);
        assert_eq!(data.common_group_count, 1);
        assert!(data.tabs.iter().any(|tab| tab.key == ProfileTabKey::Groups));
    }

    /// 秘密聊天资料页：会话 id 是 secret chat id，对端 user id 在 user_id 上。
    fn secret_profile(app: &mut App) -> (i64, i64) {
        let item = ChatItem {
            id: 4242,
            title: "Secret · 阿哲".to_string(),
            kind: ChatKind::Secret,
            user_id: Some(42),
            secret_chat_id: Some(777),
            message_auto_delete_time: 3600,
            ..Default::default()
        };
        app.open_profile(crate::store::profile::for_chat(&item));
        (42, 4242)
    }

    #[test]
    fn secret_profile_never_creates_private_chat_and_requests_counts() {
        let mut app = App::new_headless();
        let (user_id, secret_chat_id) = secret_profile(&mut app);
        assert!(
            !app.queue.contains(&format!("createPrivateChat:{user_id}")),
            "秘密聊天页已有自己的 chat id，不许 createPrivateChat（会把共享媒体串到普通私聊）"
        );
        for filter in ["photo", "document", "url", "audio", "voice", "animation"] {
            assert!(
                app.queue
                    .contains(&format!("count:{secret_chat_id}:{filter}")),
                "缺少按秘密聊天 id 发的计数请求 count:{secret_chat_id}:{filter}"
            );
        }
        assert!(
            app.queue
                .contains(&format!("profile_secret_chat:{user_id}")),
            "getSecretChat 必须发出（加密密钥卡）"
        );
        let data = app.profile_page.as_ref().expect("资料页已打开");
        assert_eq!(data.chat_id, Some(secret_chat_id));
        assert_eq!(app.profile_media_chat, Some(secret_chat_id));
        assert_eq!(data.counts_waiting, 6, "六路计数都要记进在飞数量");
    }

    #[test]
    fn secret_profile_ignores_private_chat_reply() {
        let mut app = App::new_headless();
        let (user_id, secret_chat_id) = secret_profile(&mut app);
        let _ = app.queue.drain(0.0, 64);
        // 迟到的普通私聊回复必须仍按私聊解析，不能把 chat id 当成 user id。
        app.handle_update(json!({
            "@type": "chat",
            "id": user_id,
            "title": "林晚",
            "type": { "@type": "chatTypePrivate", "user_id": user_id },
            "@extra": format!("createPrivateChat:{user_id}")
        }));
        let data = app.profile_page.as_ref().unwrap();
        assert_eq!(
            data.chat_id,
            Some(secret_chat_id),
            "秘密聊天 chat id 不许被普通私聊改写"
        );
        assert_eq!(app.profile_media_chat, Some(secret_chat_id));
        assert!(
            !app.queue.contains(&format!("count:{user_id}:photo")),
            "回复被整条丢弃后不许按普通私聊 id 补发计数"
        );
    }

    #[test]
    fn secret_profile_ignores_foreign_count_reply() {
        let mut app = App::new_headless();
        let (user_id, _) = secret_profile(&mut app);
        app.handle_update(json!({
            "@type": "foundChatMessages",
            "total_count": 99,
            "messages": [],
            "@extra": format!("count:{user_id}:photo")
        }));
        let data = app.profile_page.as_ref().unwrap();
        assert!(
            data.tab_counts.is_empty(),
            "普通私聊的计数不能写进秘密聊天资料页"
        );
    }

    #[test]
    fn secret_chat_reply_fills_secret_key() {
        let mut app = App::new_headless();
        let (user_id, _) = secret_profile(&mut app);
        // 测试 / 示例构建的密钥是假值（首字节 11）；真实回包是 key_hash 前 32 字节 0..32。
        app.handle_update(json!({
            "@type": "secretChat",
            "id": 777,
            "user_id": user_id,
            "key_hash": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
            "state": { "@type": "secretChatStateReady" },
            "@extra": format!("profile_secret_chat:{user_id}")
        }));
        let data = app.profile_page.as_ref().unwrap();
        assert_eq!(data.secret_key.as_ref().map(Vec::len), Some(32));
        assert_eq!(data.secret_key.as_ref().unwrap()[0], 0);
        assert_eq!(data.secret_key.as_ref().unwrap()[31], 31);
        assert_eq!(
            data.secret_chat_id,
            Some(777),
            "Ready 状态保留 secret chat id"
        );
    }

    fn media_page(start_id: i64, count: i64) -> serde_json::Value {
        let messages: Vec<serde_json::Value> = (0..count)
            .map(|i| {
                json!({
                    "id": start_id - i,
                    "chat_id": 1003,
                    "content": { "@type": "messagePhoto", "photo": { "sizes": [] } }
                })
            })
            .collect();
        json!({
            "@type": "foundChatMessages",
            "@extra": "profile_media:1003:Media",
            "total_count": 120,
            "next_from_message_id": start_id - count,
            "messages": messages
        })
    }

    #[test]
    fn media_pages_append_without_truncation() {
        let mut app = App::new_headless();
        open_channel(&mut app);
        app.handle_update(media_page(3000, 30));
        app.handle_update(media_page(2970, 30));
        app.handle_update(media_page(2940, 30));
        let data = app.profile_page.as_ref().unwrap();
        assert_eq!(data.media.len(), 90, "续页条目不能被 truncate 丢掉");
        assert_eq!(data.media_cursor.get(&ProfileTabKey::Media), Some(&2910));
    }

    fn open_channel(app: &mut App) {
        let item = ChatItem {
            id: 1003,
            title: "频道".to_owned(),
            kind: ChatKind::Channel,
            ..Default::default()
        };
        app.open_profile(crate::store::profile::for_chat(&item));
        app.profile_media_chat = Some(1003);
        // 测试不依赖示例数据：清空内容 / 游标，让请求从「首页未加载」开始。
        if let Some(data) = app.profile_page.as_mut() {
            data.media.clear();
            data.files.clear();
            data.links.clear();
            data.music.clear();
            data.voice.clear();
            data.stories.clear();
            data.archived_stories.clear();
            data.gifts.clear();
            data.common_groups.clear();
            data.members.clear();
            data.tabs.clear();
            data.tab_counts.clear();
            data.media_cursor.clear();
            data.media_pending.clear();
        }
    }

    #[test]
    fn media_page_is_single_flight_and_settles_on_reply() {
        let mut app = App::new_headless();
        open_channel(&mut app);
        app.request_profile_media(ProfileTabKey::Media);
        // 模拟发送：真实链路里请求先出队再回包（队列 pending 会挡住重试）。
        let _ = app.queue.drain(0.0, 24);
        let pending = app.profile_page.as_ref().unwrap().media_pending.clone();
        assert_eq!(pending.get(&ProfileTabKey::Media), Some(&0));

        // 每帧都会重入一次：在飞期间不能再排第二条。
        let queued = app.queue.pending_len() + app.queue.inflight_len();
        app.request_profile_media(ProfileTabKey::Media);
        app.request_profile_media_more(ProfileTabKey::Media);
        assert_eq!(app.queue.pending_len() + app.queue.inflight_len(), queued);

        app.handle_update(json!({
            "@type": "foundChatMessages",
            "@extra": "profile_media:1003:Media",
            "total_count": 0,
            "next_from_message_id": 0,
            "messages": []
        }));
        let data = app.profile_page.as_ref().unwrap();
        assert!(data.media_pending.is_empty());
        assert_eq!(data.media_cursor.get(&ProfileTabKey::Media), Some(&0));
        let state = app
            .profile_ui
            .tabs
            .get(&ProfileTabKey::Media)
            .cloned()
            .unwrap_or_default();
        assert!(!state.loading_more);
        assert!(state.error.is_none());
    }

    #[test]
    fn failed_page_stops_retrying_and_offers_retry() {
        let mut app = App::new_headless();
        open_channel(&mut app);
        app.request_profile_media(ProfileTabKey::Files);
        let _ = app.queue.drain(0.0, 24);
        app.handle_update(json!({
            "@type": "error",
            "code": 400,
            "message": "Bad Request: chat not found",
            "@extra": "profile_media:1003:Files"
        }));
        let data = app.profile_page.as_ref().unwrap();
        assert!(data.media_pending.is_empty());
        assert_eq!(data.media_cursor.get(&ProfileTabKey::Files), Some(&0));
        let state = app
            .profile_ui
            .tabs
            .get(&ProfileTabKey::Files)
            .cloned()
            .unwrap_or_default();
        assert!(!state.loading_more);
        assert!(state.error.is_some());

        // 失败页不能再被每帧重入重新入队。
        let queued = app.queue.pending_len() + app.queue.inflight_len();
        app.request_profile_media(ProfileTabKey::Files);
        assert_eq!(app.queue.pending_len() + app.queue.inflight_len(), queued);

        // 点「重试」才会重新请求，并清掉错误。
        app.retry_profile_media(ProfileTabKey::Files);
        assert!(app
            .profile_page
            .as_ref()
            .unwrap()
            .media_pending
            .contains_key(&ProfileTabKey::Files));
        assert!(app
            .profile_ui
            .tabs
            .get(&ProfileTabKey::Files)
            .and_then(|state| state.error.clone())
            .is_none());
    }

    #[test]
    fn timeouts_converge_profile_loading_state() {
        let mut app = App::new_headless();
        open_channel(&mut app);
        {
            let data = app.profile_page.as_mut().unwrap();
            data.counts_waiting = 2;
            data.media_pending.insert(ProfileTabKey::Media, 0);
        }
        app.profile_ui
            .set_tab_loading_more(ProfileTabKey::Media, true);

        app.note_profile_request_timeout("count:1003:photo");
        assert_eq!(app.profile_page.as_ref().unwrap().counts_waiting, 1);

        app.note_profile_request_timeout("profile_media:1003:Media");
        let data = app.profile_page.as_ref().unwrap();
        assert!(data.media_pending.is_empty());
        let state = app
            .profile_ui
            .tabs
            .get(&ProfileTabKey::Media)
            .cloned()
            .unwrap_or_default();
        assert!(!state.loading_more);
        assert!(state.error.is_some());
    }

    #[test]
    fn shared_media_rows_carry_source_ids_and_legacy_json_degrades() {
        let messages = vec![
            serde_json::json!({
                "id": 88,
                "chat_id": 77,
                "content": {
                    "@type": "messageDocument",
                    "document": { "file_name": "a.pdf", "document": { "size": 10 } }
                }
            }),
            serde_json::json!({
                "id": 90,
                "chat_id": 77,
                "content": {
                    "@type": "messageText",
                    "text": { "text": "" },
                    "link_preview_options": {
                        "url": "https://t.me/x",
                        "title": "T",
                        "site_name": "S"
                    }
                }
            }),
        ];
        let (_media, files, links, _music, _voice) = media_tiles_from_messages(&messages);
        assert_eq!(files[0].chat_id, Some(77));
        assert_eq!(files[0].message_id, Some(88));
        assert_eq!(links[0].url, "https://t.me/x");
        assert_eq!(links[0].chat_id, Some(77));
        assert_eq!(links[0].message_id, Some(90));
        // JSON 兼容路径 / 没有消息字段的输入不能 panic：id 缺失 → None → 资料页右键菜单隐藏该项。
        let legacy = serde_json::json!({
            "content": {
                "@type": "messageDocument",
                "document": { "file_name": "b.pdf", "document": { "size": 1 } }
            }
        });
        let (_media, files, _links, _music, _voice) = media_tiles_from_messages(&[legacy]);
        assert_eq!(files[0].chat_id, None);
        assert_eq!(files[0].message_id, None);
    }

    fn profile_contact(id: i64, name: &str) -> crate::store::models::ContactItem {
        crate::store::models::ContactItem {
            id,
            deleted: false,
            name: name.to_owned(),
            username: None,
            accent: 1,
            online: false,
            is_mutual_contact: false,
            status: String::new(),
            photo: None,
        }
    }

    /// 资料页里再点进另一个人的资料页是压栈，返回回上一页而不是回聊天。
    #[test]
    fn profile_back_pops_to_previous_page() {
        let mut app = App::new_headless();
        app.open_profile(crate::store::profile::for_contact(&profile_contact(
            42, "林晚",
        )));
        app.open_profile(crate::store::profile::for_contact(&profile_contact(
            43, "沈舟",
        )));
        assert_eq!(app.profile_page.as_ref().map(|data| data.id), Some(43));
        assert_eq!(app.profile_backstack.len(), 1);

        // 返回 → 回到第一个人，资料页仍然开着。
        assert!(app.back_profile());
        assert_eq!(app.profile_page.as_ref().map(|data| data.id), Some(42));
        assert!(app.profile_backstack.is_empty());

        // 栈空再返回 → 关掉资料页回聊天。
        assert!(!app.back_profile());
        assert!(app.profile_page.is_none());
    }

    /// 同一个人重复点开不压栈，否则返回会原地打转。
    #[test]
    fn profile_back_ignores_duplicate_entry() {
        let mut app = App::new_headless();
        app.open_profile(crate::store::profile::for_contact(&profile_contact(
            42, "林晚",
        )));
        app.open_profile(crate::store::profile::for_contact(&profile_contact(
            42, "林晚",
        )));
        assert!(app.profile_backstack.is_empty());
        assert!(!app.back_profile());
        assert!(app.profile_page.is_none());
    }

    /// 换会话必须关掉资料页：资料页是右栏里的一页，不是盖在聊天上的浮层。
    #[test]
    fn opening_a_chat_closes_the_profile_page() {
        let mut app = App::new_headless();
        app.open_profile(crate::store::profile::for_contact(&profile_contact(
            42, "林晚",
        )));
        app.open_profile(crate::store::profile::for_contact(&profile_contact(
            43, "沈舟",
        )));
        assert_eq!(app.profile_backstack.len(), 1);
        app.open_chat(1001);
        assert!(
            app.profile_page.is_none(),
            "换会话后右栏必须是聊天，不是资料页"
        );
        assert!(
            app.profile_backstack.is_empty(),
            "关闭资料页时返回栈要一起清掉"
        );
    }
}
