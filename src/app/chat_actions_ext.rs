//! P0 聊天动作扩展：搜索、新建会话、投票、内联键盘、组合发送与定时消息。

use std::path::PathBuf;

use serde_json::Value;

use super::*;
use crate::app::chat_actions::local_file;
use crate::app::chat_actions::{message_text_for_translation, parse_translate_extra};
use crate::data::poll_media::PollMedia;
use crate::store::models::{ChatItem, ChatKind, MessageView, UserInfo};
use crate::tdlib::api::td_api as td;

/// 定时状态 JSON → 出站声明层值（只用于 editMessageSchedulingState / sendMessage 出站包装）。
/// 入站不做 typed 反序列化，这里按 @type 手工构造出站值。
pub(super) fn scheduling_state_from_json(state: &Value) -> Option<td::MessageSchedulingState> {
    match state.get("@type").and_then(Value::as_str)? {
        "messageSchedulingStateSendAtDate" => Some(
            td::MessageSchedulingState::messageSchedulingStateSendAtDate {
                send_date: state.get("send_date").and_then(Value::as_i64)? as i32,
                repeat_period: state
                    .get("repeat_period")
                    .and_then(Value::as_i64)
                    .unwrap_or(0) as i32,
            },
        ),
        "messageSchedulingStateSendWhenVideoProcessed" => Some(
            td::MessageSchedulingState::messageSchedulingStateSendWhenVideoProcessed {
                send_date: state.get("send_date").and_then(Value::as_i64)? as i32,
            },
        ),
        "messageSchedulingStateSendWhenOnline" => {
            Some(td::MessageSchedulingState::messageSchedulingStateSendWhenOnline)
        }
        _ => None,
    }
}

fn formatted(text: &str) -> td::FormattedText {
    td::FormattedText::formattedText {
        text: text.to_owned(),
        entities: Vec::new(),
    }
}

/// 发送选项：disable_notification 来自输入框，scheduling_state 仍是 UI 侧保存的 TDLib JSON。
fn send_options(disable_notification: bool, state: &Option<Value>) -> td::MessageSendOptions {
    td::MessageSendOptions::messageSendOptions {
        suggested_post_info: None,
        disable_notification,
        from_background: false,
        protect_content: false,
        allow_paid_broadcast: false,
        paid_message_star_count: 0,
        update_order_of_installed_sticker_sets: false,
        scheduling_state: state.as_ref().and_then(scheduling_state_from_json),
        effect_id: 0,
        sending_id: 0,
        only_preview: false,
    }
}

fn parse_extra_id(extra: &str, prefix: &str) -> Option<i64> {
    extra.strip_prefix(prefix)?.parse::<i64>().ok()
}

/// 出站 `sendMessage` 的队列 key（纯函数，单测断言同一秒内不同内容不撞 key）。
///
/// `RequestQueue::push` 按 key 去重：同一秒内发两条 `sendMessage`（例如「位置 + 说明」）
/// 如果 key 只带秒级时间戳，第二条会被当成重复请求丢掉、`push` 返回 false。
/// 这里把内容类型 `tag` 拼进 key —— 同一秒、同一会话、同一类型仍然去重。
pub(crate) fn send_content_queue_key(chat_id: i64, tag: &str, now: i64) -> String {
    format!("p0_send_content:{chat_id}:{now}:{tag}")
}

/// P0 弹窗发送的目标会话校验：`0` = 弹窗没有绑定会话。
///
/// 用户看到弹窗消失、消息没发出去（AGENTS.md V3 静默失败）。
pub(crate) fn p0_send_target(chat_id: i64) -> Result<(), String> {
    if chat_id == 0 {
        Err("没有目标会话".to_string())
    } else {
        Ok(())
    }
}

/// 名片发送的资料校验：用户不在 store / 没有手机号都要返回中文原因，
pub(crate) fn p0_contact_phone(user: Option<&UserInfo>) -> Result<String, String> {
    let Some(user) = user else {
        return Err("找不到该联系人的资料".to_string());
    };
    match user.phone.as_deref().map(str::trim) {
        Some(phone) if !phone.is_empty() => Ok(phone.to_string()),
        _ => Err("该联系人没有可分享的手机号".to_string()),
    }
}

/// 清单内容校验（提交端第二层防御，V1）。
///
/// UI 侧对应`ui::overlays::p0::ChecklistDraft::validation_error`，两处判同一件事、同一份文案：
/// 界面门禁是第一层，这里是不经过界面的直达路由 / 命令入口的第二层。
pub(crate) fn p0_checklist_error(title: &str, tasks: &[String]) -> Option<&'static str> {
    if title.trim().is_empty() {
        return Some("请填写清单标题");
    }
    if tasks.iter().all(|task| task.trim().is_empty()) {
        return Some("请至少添加一个任务");
    }
    None
}

fn apply_created_chat_details(
    app: &mut App,
    chat_id: i64,
    photo: Option<PathBuf>,
    description: String,
) {
    if !description.trim().is_empty() {
        let _ = app.queue.push(
            format!("p0_chat_description:{chat_id}"),
            Priority::High,
            td::set_chat_description(chat_id, description.trim().to_owned()),
        );
    }
    if let Some(path) = photo {
        let _ = app.queue.push(
            format!("p0_chat_photo:{chat_id}"),
            Priority::High,
            td::set_chat_photo(chat_id).photo(td::InputChatPhoto::inputChatPhotoStatic {
                photo: td::InputFile::inputFileLocal {
                    path: path.to_string_lossy().into_owned(),
                },
            }),
        );
    }
}

impl App {
    pub(crate) fn search_messages(&mut self, query: &str, chat_id: Option<i64>) {
        let query = query.trim().to_owned();
        let generation = self.chat_actions.search.generation.wrapping_add(1);
        self.chat_actions.search.query = query.clone();
        self.chat_actions.search.chat_id = chat_id;
        self.chat_actions.search.results.clear();
        self.chat_actions.search.pending = !query.is_empty();
        self.chat_actions.search.generation = generation;
        if query.is_empty() {
            return;
        }
        let Some(chat_id) = chat_id else { return };
        if self.mock {
            let q = query.to_lowercase();
            self.chat_actions.search.results = self
                .messages
                .iter()
                .filter(|message| message.text.to_lowercase().contains(&q))
                .cloned()
                .collect();
            self.chat_actions.search.pending = false;
            return;
        }
        let _ = self.queue.push(
            format!("p0_search:{generation}:{chat_id}"),
            Priority::High,
            td::search_chat_messages(chat_id, query, 0, 0, 40)
                .filter(td::SearchMessagesFilter::searchMessagesFilterEmpty),
        );
    }

    pub(crate) fn on_p0_search_results(
        &mut self,
        generation: u64,
        chat_id: Option<i64>,
        messages_json: &Value,
    ) {
        if self.chat_actions.search.generation != generation
            || self.chat_actions.search.chat_id != chat_id
        {
            return;
        }
        let title = chat_id
            .and_then(|id| self.chat_by_id(id))
            .map(|chat| chat.title.clone());
        let mut results = Vec::new();
        for message in messages_json
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let view = message_from_json_with_chat_title(message, &self.users, title.as_deref());
            if view.id != 0 {
                results.push(view);
            }
        }
        self.chat_actions.search.results = results;
        self.chat_actions.search.pending = false;
        if let Some(chat_id) = chat_id {
            if self.selected_chat == Some(chat_id) {
                for result in &self.chat_actions.search.results {
                    if !self.messages.iter().any(|message| message.id == result.id) {
                        self.messages.push(result.clone());
                    }
                }
                self.messages.sort_by_key(|message| message.id);
            }
        }
    }

    pub(crate) fn create_private_chat(&mut self, user_id: i64) {
        if self.mock {
            let name = self
                .users
                .get(&user_id)
                .map(UserInfo::display)
                .or_else(|| {
                    self.contacts
                        .iter()
                        .find(|contact| contact.id == user_id)
                        .map(|contact| contact.name.clone())
                })
                .unwrap_or_else(|| "联系人".to_owned());
            let id = self.chats.ordered_ids().into_iter().max().unwrap_or(0) + 1000;
            let mut chat = ChatItem::default();
            chat.id = id;
            chat.title = name;
            chat.kind = ChatKind::Private;
            chat.user_id = Some(user_id);
            chat.order = id;
            chat.in_main = true;
            chat.last_message_date = unix_now();
            self.chats.insert(chat);
            self.open_chat(id);
            return;
        }
        let _ = self.queue.push(
            format!("p0_create_private:{user_id}"),
            Priority::High,
            td::create_private_chat(user_id, false),
        );
    }

    pub(crate) fn create_group(&mut self, title: String, user_ids: Vec<i64>) {
        if title.trim().is_empty() || user_ids.is_empty() {
            return;
        }
        if self.mock {
            let id = self.chats.ordered_ids().into_iter().max().unwrap_or(0) + 1000;
            let mut chat = ChatItem::default();
            chat.id = id;
            chat.title = title.trim().to_owned();
            chat.kind = ChatKind::Group;
            chat.basic_group_id = Some(id);
            chat.order = id;
            chat.in_main = true;
            chat.last_message_date = unix_now();
            self.chats.insert(chat);
            self.open_chat(id);
            return;
        }
        let photo = self.chat_actions.new_chat.photo.clone();
        let description = self.chat_actions.new_chat.description.clone();
        let _ = self.queue.push(
            format!(
                "p0_create_group:{}",
                if photo.is_some() { "photo" } else { "" }
            ),
            Priority::High,
            td::create_new_basic_group_chat(user_ids, title.trim().to_owned(), 0),
        );
        self.chat_actions.new_chat.pending_photo = Some((photo, description));
    }

    pub(crate) fn create_channel(&mut self, title: String, user_ids: Vec<i64>) {
        if title.trim().is_empty() {
            return;
        }
        if self.mock {
            let id = self.chats.ordered_ids().into_iter().max().unwrap_or(0) + 1000;
            let mut chat = ChatItem::default();
            chat.id = id;
            chat.title = title.trim().to_owned();
            chat.kind = ChatKind::Channel;
            chat.supergroup_id = Some(id);
            chat.order = id;
            chat.in_main = true;
            chat.last_message_date = unix_now();
            self.chats.insert(chat);
            self.open_chat(id);
            return;
        }
        let photo = self.chat_actions.new_chat.photo.clone();
        let description = self.chat_actions.new_chat.description.clone();
        let key = format!(
            "p0_create_channel:{}",
            user_ids
                .iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        let _ = self.queue.push(
            key,
            Priority::High,
            td::create_new_supergroup_chat(
                title.trim().to_owned(),
                false,
                true,
                description.trim().to_owned(),
                0,
                false,
            ),
        );
        self.chat_actions.new_chat.pending_photo = Some((photo, String::new()));
    }

    pub(crate) fn create_secret_chat(&mut self, user_id: i64) {
        if self.mock {
            self.create_private_chat(user_id);
            return;
        }
        let _ = self.queue.push(
            format!("p0_create_secret:{user_id}"),
            Priority::High,
            td::create_new_secret_chat(user_id),
        );
    }

    /// 勾选 / 取消勾选清单任务（TDLib `markChecklistTasksAsDone`）。
    ///
    /// 权限链：
    /// - 转发来的清单不能改（语言包文案 `TodoCompleteForbiddenForward`）；
    /// - 勾选任务是 Telegram Premium 功能（`TodoPremiumRequired`）；
    /// - `checklist.can_mark_tasks_as_done` 为 false = 发起人限制了编辑（`TodoCompleteForbidden`）。
    /// 本地先乐观更新（直接改清单 JSON 的 `completion_date`，气泡当帧就有反馈），
    /// TDLib 随后推的 `updateMessageContent` 会以服务端状态覆盖回来。
    pub(crate) fn mark_checklist_task(&mut self, message_id: i64, task_id: i32, done: bool) {
        // 先定位清单消息：先找主会话消息列表，再找评论线程（勾选请求的 chat_id 跟着消息所在会话走）。
        let main_chat = self.selected_chat;
        let thread_chat = self.thread.as_ref().map(|thread| thread.discussion_chat_id);
        let mut target = None;
        if let (Some(chat_id), Some(message)) = (
            main_chat,
            self.messages
                .iter()
                .find(|message| message.id == message_id),
        ) {
            target = crate::store::message::checklist_of(&message.content)
                .map(|checklist| (chat_id, message.forward.is_some(), checklist));
        }
        if target.is_none() {
            if let (Some(chat_id), Some(thread)) = (thread_chat, self.thread.as_ref()) {
                let found = thread
                    .comments
                    .iter()
                    .chain(std::iter::once(&thread.root))
                    .find(|message| message.id == message_id);
                if let Some(message) = found {
                    target = crate::store::message::checklist_of(&message.content)
                        .map(|checklist| (chat_id, message.forward.is_some(), checklist));
                }
            }
        }
        let Some((chat_id, forwarded, checklist)) = target else {
            crate::ui::components::toast::error("清单消息不在当前窗口，无法勾选任务");
            return;
        };
        if forwarded {
            crate::ui::components::toast::warning(
                crate::i18n::tr(
                    "TodoCompleteForbiddenForward",
                    "You can't edit a forwarded checklist.",
                )
                .replace("**", ""),
            );
            return;
        }
        if !self.emoji_media_premium_user() {
            crate::ui::components::toast::warning(
                crate::i18n::tr(
                    "TodoPremiumRequired",
                    "Only Telegram Premium subscribers can mark tasks as done.",
                )
                .replace("**", ""),
            );
            return;
        }
        if !checklist.can_mark_tasks_as_done {
            crate::ui::components::toast::warning(
                crate::i18n::tr(
                    "TodoCompleteForbidden",
                    "{0} has restricted others from editing this checklist.",
                )
                .replace("{0}", &crate::i18n::tr_own("发起人"))
                .replace("**", ""),
            );
            return;
        }
        // 已经是目标状态（服务端 update 可能还没到）：不重复发请求。
        if checklist
            .task(task_id)
            .is_some_and(|task| task.done == done)
        {
            return;
        }
        set_checklist_task_done(&mut self.messages, message_id, task_id, done);
        if let Some(thread) = self.thread.as_mut() {
            set_checklist_task_done(&mut thread.comments, message_id, task_id, done);
            set_checklist_task_done(
                std::slice::from_mut(&mut thread.root),
                message_id,
                task_id,
                done,
            );
        }
        if self.mock {
            return;
        }
        let (done_ids, not_done_ids) = if done {
            (vec![task_id], Vec::new())
        } else {
            (Vec::new(), vec![task_id])
        };
        if !self.queue.push(
            format!("p0_checklist:{chat_id}:{message_id}:{task_id}"),
            Priority::High,
            td::mark_checklist_tasks_as_done(chat_id, message_id, done_ids, not_done_ids),
        ) {
            // 入队失败（同 key 在飞 / 队列满）：回滚乐观状态并报错，不能留下假勾选。
            set_checklist_task_done(&mut self.messages, message_id, task_id, !done);
            if let Some(thread) = self.thread.as_mut() {
                set_checklist_task_done(&mut thread.comments, message_id, task_id, !done);
                set_checklist_task_done(
                    std::slice::from_mut(&mut thread.root),
                    message_id,
                    task_id,
                    !done,
                );
            }
            crate::ui::components::toast::error("勾选请求未能入队");
        }
    }

    pub(crate) fn vote_poll(
        &mut self,
        chat_id: i64,
        message_id: i64,
        option_ids: Vec<i32>,
    ) -> Result<(), String> {
        if option_ids.is_empty() {
            return Err("请选择投票选项".to_owned());
        }
        if self.mock {
            if let Some(message) = self
                .messages
                .iter_mut()
                .find(|message| message.id == message_id)
            {
                if let crate::store::message::MessageContent::Poll(poll) = &mut message.content {
                    for (index, option) in poll.options.iter_mut().enumerate() {
                        option.chosen = option_ids.contains(&(index as i32));
                    }
                }
            }
            return Ok(());
        }
        if self.queue.push(
            format!("p0_poll:{chat_id}:{message_id}"),
            Priority::High,
            td::set_poll_answer(chat_id, message_id, option_ids),
        ) {
            Ok(())
        } else {
            Err("投票请求未能入队".to_owned())
        }
    }

    pub(crate) fn send_poll(
        &mut self,
        chat_id: i64,
        question: String,
        description: String,
        options: Vec<String>,
        anonymous: bool,
        multiple: bool,
        quiz: bool,
        allow_adding: bool,
        allow_revoting: bool,
        shuffle: bool,
        duration: i32,
        hide_results: bool,
        solution: Option<String>,
        correct_option: Option<usize>,
        members_only: bool,
        country_codes: Vec<String>,
        media: Option<PollMedia>,
        option_media: Vec<Option<PollMedia>>,
    ) -> Result<(), String> {
        // 目标会话由弹窗绑定；不合法立刻返回中文原因，调用方 toast 且保留弹窗。
        p0_send_target(chat_id)?;
        let question = question.trim().to_owned();
        let options: Vec<String> = options
            .into_iter()
            .map(|option| option.trim().to_owned())
            .filter(|option| !option.is_empty())
            .collect();
        if question.is_empty() {
            return Err("请填写投票问题".to_owned());
        }
        if !(2..=10).contains(&options.len()) {
            return Err("投票需要 2–10 个选项".to_owned());
        }
        if quiz
            && correct_option
                .map(|index| index >= options.len())
                .unwrap_or(true)
        {
            return Err("请选择测验正确答案".to_owned());
        }
        let poll_options: Vec<td::InputPollOption> = options
            .iter()
            .enumerate()
            .map(|(index, option)| td::InputPollOption::inputPollOption {
                text: formatted(option),
                // 选项媒体（图片 / 视频 / 位置 / 链接）。下标与 options 一一对应；
                // 越界或该类媒体不支持挂选项时按「无媒体」发送，不整条失败。
                media: option_media
                    .get(index)
                    .and_then(Option::as_ref)
                    .and_then(|media| Self::poll_media(media, false)),
            })
            .collect();
        let poll_type = if quiz {
            td::InputPollType::inputPollTypeQuiz {
                correct_option_ids: vec![correct_option.unwrap_or(0) as i32],
                explanation: formatted(solution.as_deref().unwrap_or("")),
                explanation_media: None,
            }
        } else {
            td::InputPollType::inputPollTypeRegular {
                allow_adding_options: allow_adding,
            }
        };
        let content = td::InputMessageContent::inputMessagePoll {
            question: formatted(&question),
            options: Some(poll_options),
            description: formatted(description.trim()),
            // 简介媒体（图片 / 视频 / 音乐 / 位置）。
            media: media
                .as_ref()
                .and_then(|media| Self::poll_media(media, true)),
            is_anonymous: anonymous,
            allows_multiple_answers: multiple,
            allows_revoting: allow_revoting,
            // 频道专属：仅订阅者投票 / 限制国家（非频道时 UI 已清零，这里原样透传）。
            members_only,
            country_codes,
            shuffle_options: shuffle,
            hide_results_until_closes: hide_results,
            r#type: poll_type,
            open_period: duration,
            close_date: 0,
            is_closed: false,
        };
        self.send_input_content(chat_id, content, "poll")
    }

    /// 投票媒体 → TDLib InputPollMedia。
    ///
    /// for_description = true 时按简介的允许集合过滤（图片 / 视频 / 音乐 / 位置），
    /// 否则按选项的允许集合（图片 / 视频 / 贴纸 / 位置 / 链接）。不支持的组合返回 None，
    /// 调用方按「没有媒体」发送（不整条投票失败）。
    fn poll_media(media: &PollMedia, for_description: bool) -> Option<td::InputPollMedia> {
        let allowed = if for_description {
            media.allowed_for_description()
        } else {
            media.allowed_for_option()
        };
        if !allowed {
            eprintln!(
                "[poll] 跳过不支持的媒体组合：{:?}（简介={for_description}）",
                media.kind()
            );
            return None;
        }
        Some(match media {
            PollMedia::Photo {
                path,
                width,
                height,
            } => td::InputPollMedia::inputPollMediaPhoto {
                photo: td::InputPhoto::inputPhoto {
                    photo: local_file(path),
                    thumbnail: None,
                    video: None,
                    added_sticker_file_ids: Vec::new(),
                    width: *width,
                    height: *height,
                },
            },
            PollMedia::Video {
                path,
                width,
                height,
                duration,
            } => td::InputPollMedia::inputPollMediaVideo {
                video: td::InputVideo::inputVideo {
                    video: local_file(path),
                    thumbnail: None,
                    cover: None,
                    start_timestamp: 0,
                    added_sticker_file_ids: Vec::new(),
                    duration: *duration,
                    width: *width,
                    height: *height,
                    supports_streaming: true,
                },
            },
            PollMedia::Audio { path, duration } => td::InputPollMedia::inputPollMediaAudio {
                audio: td::InputAudio::inputAudio {
                    audio: local_file(path),
                    album_cover_thumbnail: None,
                    duration: *duration,
                    title: String::new(),
                    performer: String::new(),
                },
            },
            PollMedia::Sticker {
                file_id,
                width,
                height,
                ..
            } => td::InputPollMedia::inputPollMediaSticker {
                sticker: td::InputSticker::inputSticker {
                    sticker: td::InputFile::inputFileId { id: *file_id },
                    thumbnail: None,
                    width: *width,
                    height: *height,
                },
            },
            PollMedia::Location {
                latitude,
                longitude,
                ..
            } => td::InputPollMedia::inputPollMediaLocation {
                location: td::Location::location {
                    latitude: *latitude,
                    longitude: *longitude,
                    horizontal_accuracy: 0.0,
                },
            },
            PollMedia::Link { url } => td::InputPollMedia::inputPollMediaLink { url: url.clone() },
        })
    }

    /// 发送清单。目标会话由弹窗绑定；标题 / 任务不合法返回中文原因（V3 不静默）。
    pub(crate) fn send_checklist(
        &mut self,
        chat_id: i64,
        title: String,
        tasks: Vec<String>,
        others_can_add_tasks: bool,
        others_can_mark_tasks_as_done: bool,
    ) -> Result<(), String> {
        p0_send_target(chat_id)?;
        if let Some(reason) = p0_checklist_error(&title, &tasks) {
            return Err(reason.to_string());
        }
        let tasks: Vec<td::InputChecklistTask> = tasks
            .into_iter()
            .filter(|task| !task.trim().is_empty())
            .enumerate()
            .map(|(index, task)| td::InputChecklistTask::inputChecklistTask {
                id: index as i32 + 1,
                text: formatted(task.trim()),
            })
            .collect();
        let content = td::InputMessageContent::inputMessageChecklist {
            checklist: td::InputChecklist::inputChecklist {
                title: formatted(title.trim()),
                tasks,
                // 两个开关来自清单弹窗（TDLib 的 others_can_*）。
                others_can_add_tasks,
                others_can_mark_tasks_as_done,
            },
        };
        self.send_input_content(chat_id, content, "checklist")
    }

    /// 发送位置 + 可选说明。
    ///
    /// 返回 `Err` 只表示**位置本身没发出去**（调用方保留弹窗重试）；说明是第二条消息，
    /// 失败时位置已经送达，改用 toast 上报（返回 `Err` 会让用户重发一遍位置）。
    ///
    /// `live_period` 是实时位置的共享时长（秒），`0` = 普通位置。两者在 TDLib 里是
    /// **两个不同的构造器**：
    /// - `inputMessageLocation { location }` —— 只有 `location` 一个字段，放不下时长；
    /// - `inputMessageLiveLocation { location: LiveLocation }` —— 时长在 `LiveLocation`
    ///   里（`assets/td_api.tl:6789` / `:682`，允许 `60..=86400` 或 `0x7FFFFFFF`）。
    ///
    /// 所以这里按 `live_period > 0` 分两条路径，而不是给普通位置硬塞字段。
    pub(crate) fn send_location(
        &mut self,
        chat_id: i64,
        latitude: f64,
        longitude: f64,
        caption: String,
        live_period: i32,
    ) -> Result<(), String> {
        p0_send_target(chat_id)?;
        let location = td::Location::location {
            latitude,
            longitude,
            horizontal_accuracy: 0.0,
        };
        let live_period = location_live_period(live_period);
        let content = if live_period > 0 {
            td::InputMessageContent::inputMessageLiveLocation {
                location: td::LiveLocation::liveLocation {
                    location,
                    live_period,
                    // 方向 / 邻近提醒：本客户端不采集设备传感器，按 0（未知）发。
                    heading: 0,
                    proximity_alert_radius: 0,
                },
            }
        } else {
            td::InputMessageContent::inputMessageLocation { location }
        };
        // 位置本体先发；这里失败 = 一条都没发出去，Err 交给调用方（toast + 保留弹窗）。
        self.send_input_content(chat_id, content, "location")?;
        let caption = caption.trim();
        if !caption.is_empty() {
            // 说明是同一秒内的第二条 sendMessage：key 后缀必须与位置不同，
            let text = td::InputMessageContent::inputMessageText {
                text: formatted(caption),
                link_preview_options: None,
                clear_draft: false,
            };
            if let Err(error) = self.send_input_content(chat_id, text, "caption") {
                eprintln!("[p0] 位置已发送，说明发送失败：{error}");
                crate::ui::components::toast::error(format!("位置已发送，但说明发送失败：{error}"));
            }
        }
        Ok(())
    }

    /// 发送名片。目标会话由弹窗绑定；用户缺失 / 没有手机号都返回中文原因。
    pub(crate) fn send_contact(&mut self, chat_id: i64, user_id: i64) -> Result<(), String> {
        p0_send_target(chat_id)?;
        let Some(user) = self.users.get(&user_id) else {
            return Err("找不到该联系人的资料".to_string());
        };
        let phone_number = p0_contact_phone(Some(user))?;
        let contact = td::Contact::contact {
            phone_number,
            first_name: user.first_name.clone(),
            last_name: user.last_name.clone(),
            vcard: String::new(),
            user_id: user.id,
        };
        self.send_input_content(
            chat_id,
            td::InputMessageContent::inputMessageContact { contact },
            "contact",
        )
    }

    /// 发一条 `sendMessage`。
    ///
    /// `tag` 是内容类型（poll / checklist / location / caption / contact），拼进队列 key：
    /// 同一秒内的多条发送必须用不同的 key，否则后一条会被 `RequestQueue` 去重扔掉。
    fn send_input_content(
        &mut self,
        chat_id: i64,
        content: td::InputMessageContent,
        tag: &str,
    ) -> Result<(), String> {
        if chat_id == 0 {
            return Err("没有目标会话".to_owned());
        }
        if self.mock {
            let id = self
                .messages
                .iter()
                .map(|message| message.id)
                .max()
                .unwrap_or(0)
                + 1;
            self.messages.push(MessageView {
                id,
                outgoing: true,
                sender: "我".to_owned(),
                text: serde_json::to_value(&content)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("@type")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| "消息".to_owned()),
                date: unix_now(),
                ..MessageView::default()
            });
            return Ok(());
        }
        let options = send_options(
            self.chat_actions.composer.disable_notification,
            &self.chat_actions.composer.scheduling_state,
        );
        let mut request = td::send_message(chat_id, content).options(options);
        // 话题详情：把话题 id 一起发出去（这层 send 覆盖贴纸 / 文件 / 轮询等所有内容）。
        if let Some(topic) = self.outgoing_topic_input() {
            request = request.topic_id(topic);
        }
        if self.queue.push(
            send_content_queue_key(chat_id, tag, unix_now()),
            Priority::High,
            request,
        ) {
            Ok(())
        } else {
            Err("发送请求未能入队".to_owned())
        }
    }

    pub(crate) fn get_scheduled_messages(&mut self, chat_id: i64) {
        if self.mock {
            self.chat_actions.scheduled.insert(
                chat_id,
                self.messages
                    .iter()
                    .filter(|message| message.scheduled)
                    .cloned()
                    .collect(),
            );
            return;
        }
        let _ = self.queue.push(
            format!("p0_scheduled:{chat_id}"),
            Priority::High,
            td::get_chat_scheduled_messages(chat_id),
        );
    }

    pub(crate) fn on_p0_scheduled_messages(&mut self, chat_id: i64, messages_json: &Value) {
        let title = self.chat_by_id(chat_id).map(|chat| chat.title.clone());
        let messages = messages_json
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|message| {
                message_from_json_with_chat_title(message, &self.users, title.as_deref())
            })
            .filter(|message| message.id != 0)
            .collect();
        self.chat_actions.scheduled.insert(chat_id, messages);
    }

    pub(crate) fn edit_scheduled_message(
        &mut self,
        chat_id: i64,
        message_id: i64,
        scheduling_state: Option<Value>,
    ) -> Result<(), String> {
        if self.mock {
            if let Some(messages) = self.chat_actions.scheduled.get_mut(&chat_id) {
                if scheduling_state.is_none() {
                    messages.retain(|message| message.id != message_id);
                }
            }
            return Ok(());
        }
        let mut request = td::edit_message_scheduling_state(chat_id, message_id);
        if let Some(state) = scheduling_state
            .as_ref()
            .and_then(scheduling_state_from_json)
        {
            request = request.scheduling_state(state);
        }
        if self.queue.push(
            format!("p0_scheduled_edit:{chat_id}:{message_id}"),
            Priority::High,
            request,
        ) {
            Ok(())
        } else {
            Err("定时消息请求未能入队".to_owned())
        }
    }

    pub(crate) fn delete_scheduled_message(
        &mut self,
        chat_id: i64,
        message_id: i64,
    ) -> Result<(), String> {
        if self.mock {
            if let Some(messages) = self.chat_actions.scheduled.get_mut(&chat_id) {
                messages.retain(|message| message.id != message_id);
            }
            return Ok(());
        }
        if self.queue.push(
            format!("p0_scheduled_delete:{chat_id}:{message_id}"),
            Priority::High,
            td::delete_messages(chat_id, vec![message_id], true),
        ) {
            Ok(())
        } else {
            Err("删除定时消息请求未能入队".to_owned())
        }
    }

    /// 右键「翻译」的统一入口（弹窗 / 气泡内附加 / 原位替换三种模式共用）。
    ///
    /// mode 0：先打开翻译弹窗（原文取自消息快照）再请求译文，弹窗自己显示加载态；
    /// mode 1 / 2：气泡里还没有内联 loading 槽位，先给一次「正在翻译…」提示，
    /// 保证「点了之后立刻有可见反馈」（AGENTS 交互红线）。
    pub(crate) fn translate_from_menu(&mut self, ctx: &eframe::egui::Context, message_id: i64) {
        let mode = self.settings.translate.mode.min(2);
        // 相册 / 媒体：caption 可能在同组另一条消息上，必须用取文本的统一入口。
        let original = message_text_for_translation(&self.messages, message_id);
        let has_text = !original.trim().is_empty();
        if mode == 0 {
            // 无论有没有原文都开弹窗：没有可翻译文本时弹窗里写明原因。
            // 「点了翻译一定有可见结果」（AGENTS 交互红线第 3 条）。
            if let Some(chat_id) = self.selected_chat {
                crate::ui::pages::message::translation::open_dialog(
                    ctx, chat_id, message_id, original,
                );
            }
        }
        if !has_text {
            if mode == 0 {
                crate::ui::pages::message::translation::note_no_text(message_id);
            } else {
                crate::ui::components::toast::info(crate::i18n::tr("NoText", "没有可翻译的文本"));
            }
            return;
        }
        let was_pending = crate::ui::pages::message::translation::is_pending(message_id);
        self.translate_message(message_id);
        // 首帧反馈：气泡内附加 / 原位替换没有内联 loading 槽位，先给一次「正在翻译…」。
        // 已在翻译中时不重复弹（重复点击由 translate_message 的去重分支给提示）。
        if mode != 0
            && !was_pending
            && crate::ui::pages::message::translation::is_pending(message_id)
        {
            crate::ui::components::toast::info(crate::i18n::tr("Loading", "正在翻译…"));
        }
    }

    pub(crate) fn on_p0_ext_response(&mut self, kind: &str, extra: &str, update: &Value) -> bool {
        // 右键翻译的错误回包（`p0_translate:{chat_id}:{message_id}[:{target}]`）。
        // 成功回包在 on_p0_response 里已被消费；只有错误会落到这里，必须 toast + 日志。
        if kind == "error" {
            if let Some((_, message_id)) = parse_translate_extra(extra) {
                let code = update.get("code").and_then(Value::as_i64).unwrap_or(0);
                let message = update
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                self.fail_message_translation(message_id, format!("TDLib error {code}: {message}"));
                return true;
            }
        }
        if let Some(rest) = extra.strip_prefix("p0_search:") {
            let mut parts = rest.split(':');
            if let (Some(generation), Some(chat_id)) = (
                parts.next().and_then(|value| value.parse::<u64>().ok()),
                parts.next().and_then(|value| value.parse::<i64>().ok()),
            ) {
                if kind == "messages" {
                    self.on_p0_search_results(generation, Some(chat_id), update);
                }
                return true;
            }
        }

        if extra.starts_with("p0_scheduled:") {
            if let Some(chat_id) = parse_extra_id(extra, "p0_scheduled:") {
                if kind == "messages" {
                    self.on_p0_scheduled_messages(chat_id, update);
                }
                return true;
            }
        }
        if kind == "createdBasicGroupChat" && extra.starts_with("p0_create_group:") {
            if let Some(chat_id) = update.get("chat_id").and_then(Value::as_i64) {
                if let Some((photo, description)) = self.chat_actions.new_chat.pending_photo.take()
                {
                    apply_created_chat_details(self, chat_id, photo, description);
                }
                self.open_chat(chat_id);
            }
            return true;
        }
        if kind == "chat"
            && (extra.starts_with("p0_create_private:")
                || extra.starts_with("p0_create_secret:")
                || extra.starts_with("p0_create_channel:"))
        {
            if let Some(chat_id) = update.get("id").and_then(Value::as_i64) {
                if extra.starts_with("p0_create_channel:") {
                    if let Some(ids) = extra.strip_prefix("p0_create_channel:") {
                        for user_id in ids.split(',').filter_map(|value| value.parse::<i64>().ok())
                        {
                            let _ = self.queue.push(
                                format!("p0_add_member:{chat_id}:{user_id}"),
                                Priority::Normal,
                                td::add_chat_member(chat_id, user_id, 50),
                            );
                        }
                    }
                }
                if extra.starts_with("p0_create_channel:") {
                    if let Some((photo, _)) = self.chat_actions.new_chat.pending_photo.take() {
                        apply_created_chat_details(self, chat_id, photo, String::new());
                    }
                }
                self.open_chat(chat_id);
            }
            return true;
        }

        false
    }
}

/// 实时位置的时长收敛（V1 第二层防御：绕过弹窗的直达路由也要过这一关）。
///
/// TDLib `LiveLocation.live_period` 只接受 `0x7FFFFFFF`（永久）或 `60..=86400`；
/// 传区间外的值会被 TDLib 拒绝，所以发送前统一收敛。`0` = 普通位置。
/// 与弹窗侧 `LocationDraft::send_action` 同一口径（那边是 UI 门禁，这里是提交端）。
fn location_live_period(seconds: i32) -> i32 {
    if seconds <= 0 {
        0
    } else {
        seconds.clamp(60, 86_400)
    }
}

/// 乐观更新：把 `message_id` 这条清单消息里 `task_id` 的 `completion_date` 改写。
///
/// TDLib 用 `completion_date != 0` 表示已完成（见 `assets/td_api.tl` 的
/// `checklistTask`）；这里只需要「非 0 / 0」两态，勾选时间戳由服务端回包覆盖。
/// 只改目标消息本身，绝不碰别的清单。
fn set_checklist_task_done(
    messages: &mut [MessageView],
    message_id: i64,
    task_id: i32,
    done: bool,
) {
    for message in messages.iter_mut() {
        if message.id != message_id {
            continue;
        }
        let crate::store::message::MessageContent::Raw(raw) = &mut message.content else {
            continue;
        };
        if raw.kind != "messageChecklist" {
            continue;
        }
        let key = if raw.data.get("list").is_some() {
            "list"
        } else {
            "checklist"
        };
        let Some(list) = raw.data.get_mut(key) else {
            continue;
        };
        let Some(tasks) = list.get_mut("tasks").and_then(Value::as_array_mut) else {
            continue;
        };
        for task in tasks.iter_mut() {
            if task.get("id").and_then(Value::as_i64) != Some(task_id as i64) {
                continue;
            }
            let Some(object) = task.as_object_mut() else {
                continue;
            };
            object.insert(
                "completion_date".to_owned(),
                Value::from(if done { 1 } else { 0 }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 位置 + 说明是同一秒内的两条 sendMessage：key 必须不同，
    #[test]
    fn location_and_caption_queue_keys_differ_within_same_second() {
        let now = 1_700_000_000;
        let location = send_content_queue_key(7, "location", now);
        let caption = send_content_queue_key(7, "caption", now);
        assert_ne!(location, caption);
        // 同一内容类型、同一秒仍然同 key：真正的重复请求要能去重。
        assert_eq!(location, send_content_queue_key(7, "location", now));
        assert_eq!(caption, send_content_queue_key(7, "caption", now));
        // 跨秒 / 跨会话互不干扰。
        assert_ne!(location, send_content_queue_key(7, "location", now + 1));
        assert_ne!(location, send_content_queue_key(8, "location", now));
    }

    #[test]
    fn zero_chat_id_is_rejected_with_reason() {
        let error = p0_send_target(0).unwrap_err();
        assert!(error.contains("会话"), "{error}");
        assert!(p0_send_target(-1_001_234_567_890).is_ok());
    }

    /// 实时位置时长在提交端也要收敛（V1 第二层防御）：
    /// 区间外的值 TDLib 会直接拒绝，不能指望 UI 一定传对。
    #[test]
    fn live_period_is_clamped_at_the_send_boundary() {
        // 0 / 负数 = 普通位置（走 inputMessageLocation，不带 live_period）。
        assert_eq!(location_live_period(0), 0);
        assert_eq!(location_live_period(-1), 0);
        // 合法档位原样透传。
        for period in [900, 3600, 28800] {
            assert_eq!(location_live_period(period), period);
        }
        // 太小抬到 60 秒，太大压到一天（LiveLocation 的合法区间）。
        assert_eq!(location_live_period(1), 60);
        assert_eq!(location_live_period(59), 60);
        assert_eq!(location_live_period(86_401), 86_400);
        assert_eq!(location_live_period(i32::MAX), 86_400);
    }

    #[test]
    fn contact_send_requires_known_user_with_number() {
        assert!(p0_contact_phone(None).is_err());
        let mut user = UserInfo::default();
        assert!(p0_contact_phone(Some(&user)).is_err());
        user.phone = Some("   ".into());
        assert!(p0_contact_phone(Some(&user)).is_err());
        user.phone = Some(" +86 138 0000 0000 ".into());
        assert_eq!(p0_contact_phone(Some(&user)).unwrap(), "+86 138 0000 0000");
    }

    #[test]
    fn checklist_send_requires_title_and_one_task() {
        assert_eq!(
            p0_checklist_error("  ", &["甲".into()]),
            Some("请填写清单标题")
        );
        assert_eq!(p0_checklist_error("清单", &[]), Some("请至少添加一个任务"));
        assert_eq!(
            p0_checklist_error("清单", &[" ".into()]),
            Some("请至少添加一个任务")
        );
        assert_eq!(p0_checklist_error(" 清单 ", &[" 甲 ".into()]), None);
    }
}

#[cfg(test)]
mod checklist_tests {
    use super::*;
    use crate::store::message::{MessageContent, RawContent};
    use crate::store::models::UserInfo;

    /// 一条真实形状的清单消息（`messageChecklist` 的 content 结构见 `assets/td_api.tl`）。
    fn checklist_message(id: i64, can_mark: bool, completion_dates: [i64; 2]) -> MessageView {
        MessageView {
            id,
            content: MessageContent::Raw(RawContent {
                kind: "messageChecklist".to_owned(),
                data: serde_json::json!({
                    "@type": "messageChecklist",
                    "list": {
                        "title": { "text": "发布前检查项", "entities": [] },
                        "tasks": [
                            {
                                "id": 1,
                                "text": { "text": "任务一", "entities": [] },
                                "completed_by": null,
                                "completion_date": completion_dates[0],
                            },
                            {
                                "id": 2,
                                "text": { "text": "任务二", "entities": [] },
                                "completed_by": null,
                                "completion_date": completion_dates[1],
                            }
                        ],
                        "others_can_add_tasks": true,
                        "can_add_tasks": true,
                        "others_can_mark_tasks_as_done": true,
                        "can_mark_tasks_as_done": can_mark,
                    }
                }),
            }),
            ..MessageView::default()
        }
    }

    fn app_with(premium: bool, can_mark: bool) -> App {
        let mut app = App::new_headless();
        // 示例模式：勾选只走本地乐观更新，不发 TDLib 请求。
        app.mock = true;
        app.selected_chat = Some(5);
        app.self_user_id = Some(1);
        app.users.insert(
            1,
            UserInfo {
                id: 1,
                is_premium: premium,
                ..UserInfo::default()
            },
        );
        app.messages = vec![checklist_message(10, can_mark, [0, 0])];
        app
    }

    fn task_done(app: &App, message_id: i64, task_id: i32) -> bool {
        let message = app
            .messages
            .iter()
            .find(|message| message.id == message_id)
            .expect("清单消息");
        crate::store::message::checklist_of(&message.content)
            .and_then(|checklist| checklist.task(task_id).map(|task| task.done))
            .expect("任务存在")
    }

    /// 会员 + 有勾选权限：本地立刻勾上（乐观更新），再点一次取消。
    #[test]
    fn premium_member_can_toggle_task() {
        let mut app = app_with(true, true);
        app.mark_checklist_task(10, 2, true);
        assert!(task_done(&app, 10, 2));
        app.mark_checklist_task(10, 2, false);
        assert!(!task_done(&app, 10, 2));
    }

    /// 非会员：Premium 专属功能，一个字段都不许改。
    #[test]
    fn non_premium_cannot_toggle_task() {
        let mut app = app_with(false, true);
        app.mark_checklist_task(10, 2, true);
        assert!(!task_done(&app, 10, 2));
    }

    /// 发起人限制了勾选（`can_mark_tasks_as_done = false`）：即使会员也不能改。
    #[test]
    fn restricted_checklist_cannot_be_marked() {
        let mut app = app_with(true, false);
        app.mark_checklist_task(10, 2, true);
        assert!(!task_done(&app, 10, 2));
    }

    /// 转发的清单不能改（官方 `TodoCompleteForbiddenForward`）。
    #[test]
    fn forwarded_checklist_cannot_be_marked() {
        let mut app = app_with(true, true);
        if let Some(message) = app.messages.first_mut() {
            message.forward = Some(crate::store::message::ForwardInfo {
                from: "转发来源".to_owned(),
                ..Default::default()
            });
        }
        app.mark_checklist_task(10, 2, true);
        assert!(!task_done(&app, 10, 2));
    }

    /// 任务已经是目标状态：不重复请求（避免 TDLib 回 TODO_NOT_MODIFIED）。
    #[test]
    fn already_done_task_is_not_resent() {
        let mut app = App::new_headless();
        app.mock = true;
        app.selected_chat = Some(5);
        app.self_user_id = Some(1);
        app.users.insert(
            1,
            UserInfo {
                id: 1,
                is_premium: true,
                ..UserInfo::default()
            },
        );
        app.messages = vec![checklist_message(10, true, [1, 0])];
        // 任务 1 已完成：再「勾选」不会改变任何状态。
        app.mark_checklist_task(10, 1, true);
        assert!(task_done(&app, 10, 1));
        // 取消则生效。
        app.mark_checklist_task(10, 1, false);
        assert!(!task_done(&app, 10, 1));
    }
}
