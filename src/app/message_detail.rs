//! Chat-detail navigation and message interaction bridge.
use super::*;
use crate::tdlib::api::td_api as td;

impl App {
    pub(crate) fn reset_message_detail(&mut self) {
        self.message_detail = MessageDetailState::default();
    }

    /// 退出会话时把阅读锚点落盘。
    ///
    /// 每帧写进 `message_detail.reading_position` 的 `read_inbox_max_id` 来自那一帧的
    /// 会话快照：滚动触发的 `view_messages` → `updateChatReadInbox` 往往晚于最后一帧
    /// 到达。直接落盘旧值会让下次 open_chat 的 `saved.read_inbox_max_id == last_read`
    /// 判定把锚点当成过期位置丢掉，重新跳回未读 / 底部。退出时用会话当前的
    /// `LastReadInboxMessageId` 写 `ReadInboxMaxId`，再连同 Index / Pixel 一起保存。
    pub(super) fn save_reading_position(&self) {
        let Some((chat_id, position)) = self.reading_position_to_save() else {
            return;
        };
        if let Some(dir) = self.accounts.account_dir(self.accounts.active_id()) {
            super::reading_position::save(&super::reading_position::path(&dir, chat_id), position);
        }
    }

    /// 待持久化的阅读锚点（不写盘）：返回 None 表示这次不覆盖旧记录。
    ///
    /// 首屏定位还没收敛（`initial_pending`）时历史从未停稳，旧记录描述得更准，
    /// 保持不动；已读标记则用会话当前值刷新，而不是每帧快照里的旧值。
    fn reading_position_to_save(
        &self,
    ) -> Option<(i64, super::reading_position::SavedReadingPosition)> {
        let chat_id = self.selected_chat?;
        let position = self.message_detail.reading_position?;
        if self.message_detail.initial_pending {
            return None;
        }
        let position = position.with_read_marker(self.chats.last_read_inbox_message_id(chat_id));
        Some((chat_id, position))
    }

    /// 打开会话（必要时）并定位到指定消息。
    ///
    /// 资料页共享内容 / 全局搜索结果 / 消息链接 / 音乐播放器都走这里：各调用点自己
    /// 组合 `open_chat` + `jump_to_message` 时最容易漏掉会话快照（跳过去只有一个
    /// 转圈占位）和「跳转优先于阅读位置恢复」（目标贴在页头下面看不见）。
    pub(crate) fn jump_to_message_in_chat(&mut self, chat_id: i64, message_id: i64) {
        if chat_id == 0
            || self.chat_needs_contact_confirm(chat_id).is_some()
            || (message_id > 0
                && self.route == Route::Chats
                && self.selected_chat == Some(chat_id)
                && self.profile_page.is_none()
                && !self.group_edit_active()
                && !self.pinned.page_open)
        {
            self.jump_to_message_in_chat_now(chat_id, message_id);
            return;
        }
        self.request_page_transition(
            crate::ui::layout::page_transition::Direction::Forward,
            move |app| app.jump_to_message_in_chat_now(chat_id, message_id),
        );
    }

    /// 从对话列表 / 搜索结果的根入口跳到指定消息：先清空旧详情历史再打开目标。
    pub(crate) fn open_chat_jump_to_message_from_root(&mut self, chat_id: i64, message_id: i64) {
        if chat_id == 0 {
            eprintln!("[jump] 目标会话 id 为 0，无法定位消息 {message_id}");
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.can_t_locate_this_message",
            ));
            return;
        }
        self.request_page_transition(
            crate::ui::layout::page_transition::Direction::Forward,
            move |app| app.open_chat_jump_to_message_from_root_now(chat_id, message_id),
        );
    }

    fn open_chat_jump_to_message_from_root_now(&mut self, chat_id: i64, message_id: i64) {
        self.clear_detail_history();
        self.profile_origin = None;
        self.close_profile();
        self.close_group_edit();
        self.route = if self.route == Route::Archived {
            Route::Archived
        } else {
            Route::Chats
        };
        self.topics.panel = None;
        self.open_chat_with_topic_now(chat_id, None);
        if message_id > 0 {
            self.jump_to_message(message_id);
        }
    }

    fn jump_to_message_in_chat_now(&mut self, chat_id: i64, message_id: i64) {
        if chat_id == 0 {
            // 资料页媒体行 / 链接可能拿不到来源会话（chat_id 缺省为 0）：
            // 定位不可能成立，必须给可见错误，不能静默 return（V3）。
            eprintln!("[jump] 目标会话 id 为 0，无法定位消息 {message_id}");
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.can_t_locate_this_message",
            ));
            return;
        }
        if message_id <= 0 {
            // 只指向会话 / 话题（没有具体消息）：普通打开即可。
            self.open_chat(chat_id);
            return;
        }
        if self.selected_chat == Some(chat_id) && !self.mock {
            // 同一会话内跳转：不重开会话。重开会清空窗口、重拉首页，目标先被清掉、
            // 消息流整段重建，定位会闪一下甚至落空。
            self.jump_to_message(message_id);
            return;
        }
        // open_chat 负责会话快照（getChat）、分页重置与首屏首页请求。
        self.open_chat(chat_id);
        self.jump_to_message(message_id);
    }

    pub(crate) fn jump_to_message(&mut self, message_id: i64) {
        if message_id <= 0 {
            return;
        }
        self.message_detail.jump_state.request_message(message_id);
        // 显式跳转优先于「打开会话定位未读」：丢掉未读定位，记下等待起点（超时后放弃）。
        self.message_detail.pending_unread = false;
        // 置底 / 未读边界的整窗请求还在飞时，用户又点了消息跳转：作废旧回包。
        if self.history.slice_jump.take().is_some() {
            self.history.generation = self.history.generation.wrapping_add(1);
            self.history.pending = false;
            self.history.attempts = 0;
            self.history.sent_at = None;
            self.requested_slices.clear();
        }
        self.message_detail.jump_target_since = Some(self.clock);
        self.message_detail.at_bottom = false;
        self.message_detail.force_bottom = false;
        self.message_detail.force_bottom_at = None;
        self.message_detail.force_bottom_settle = 0;
        self.message_detail.bottom_content_height = 0.0;
        // 显式跳转同样优先于「恢复阅读位置」的首屏定位：initial_pending 期间消息流按
        // 顶部对齐（Align::Min + 阅读位置 offset），目标会被顶到视口最上面、压在浮动
        // 页头下面，看起来就是「跳转不准确」。清掉首屏定位后按 Align::Center 居中。
        self.message_detail.initial_pending = false;
        self.message_detail.initial_position = None;
        self.message_detail.jump_state.tick();
        if !self.mock && !self.messages.iter().any(|message| message.id == message_id) {
            self.load_message_slice(message_id);
        }
    }

    pub(crate) fn open_reaction_picker(&mut self, message_id: i64, anchor: egui::Rect) {
        // V1 第二层防御：即便菜单入口被绕过，也在打开选择器前再判一次回应权限。
        if self
            .messages
            .iter()
            .find(|message| message.id == message_id)
            .is_some_and(|message| message.ephemeral)
        {
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.message.ephemeral_action_unavailable",
            ));
            return;
        }
        if !self.can_react_in_chat(self.selected_chat) {
            crate::ui::components::toast::error("当前会话无权添加回应");
            return;
        }
        self.request_emoji_picker();
        let mut state = crate::ui::overlays::emoji_picker::PickerState::new(
            crate::ui::overlays::emoji_picker::Host::Reaction { message_id },
        )
        .with_anchor(anchor);
        // 从回应胶囊展开时记录起点：选择器会用 TSTransform 从这颗胶囊长到最终面板。
        if anchor.is_positive() {
            state.open_anim = Some(crate::ui::overlays::emoji_picker::OpenAnim {
                started: std::time::Instant::now(),
                from: anchor,
            });
        }
        state.set_recent(self.settings.emoji.recent.iter().cloned());
        state.set_custom_groups(self.emoji_picker_groups());
        // 频道可以限定反应集：限定后选择器里只能选允许的那些（V1）。
        state.set_allowed_reactions(self.chat_reactions_allowed(self.selected_chat));
        // TDLib 的 allow_custom_emoji（频道恒 false）：决定选择器里能不能出现
        // 自定义（TGS 动态）emoji 分组。频道即使响应还没回来也先按 false 处理——
        // TDLib 明确「频道聊天排除自定义反应」，等回包再纠正反而会闪一下动态 emoji。
        let is_channel = self
            .selected_chat
            .and_then(|id| self.chat_by_id(id))
            .is_some_and(|chat| matches!(chat.kind, crate::store::models::ChatKind::Channel));
        let available = self
            .selected_chat
            .and_then(|id| self.message_reactions_available.get(&id))
            .cloned();
        state.allow_custom_emoji = Some(
            available
                .as_ref()
                .map(|available| available.allow_custom)
                .unwrap_or(!is_channel),
        );
        // 展开面板内容取自 TDLib 的 top / recent / popular 三组。
        if let Some(available) = available.as_ref() {
            state.reaction_top = available.top.clone();
            state.reaction_recent = available.recent.clone();
            state.reaction_popular = available.popular.clone();
            let custom_ids = available.custom_emoji_ids();
            if !custom_ids.is_empty() {
                self.ensure_custom_emojis(custom_ids);
            }
        }
        // 选择器可能先于右键预取被打开：这里补一次请求，回包后 allow_custom 才准确。
        if let Some(cid) = self.selected_chat {
            self.prefetch_available_reactions(cid, message_id);
        }
        self.emoji_picker = Some(state);
    }

    /// 把一条带有未读 @ / 回应提示的消息标为已读。
    ///
    /// 不走 `readAllChat*`：用户只点了这一条消息的提示，不能顺手清掉同会话其它
    /// 未读提及 / 回应。TDLib 的 `viewMessages(force_read=true)` 正好只清除传入
    /// 消息上的 `contains_unread_mention` 与 `unread_reactions`。
    pub(crate) fn mark_message_read(&mut self, message_id: i64) {
        let chat_id = if let Some(thread) = self.thread.as_ref() {
            if thread.root.id == message_id {
                Some(thread.channel_id)
            } else if thread
                .comments
                .iter()
                .any(|message| message.id == message_id)
            {
                Some(thread.discussion_chat_id)
            } else {
                self.selected_chat
            }
        } else {
            self.selected_chat
        };
        let Some(chat_id) = chat_id.filter(|chat_id| *chat_id != 0) else {
            eprintln!("[read] 无可用的会话上下文，无法标记消息 {message_id}");
            crate::ui::components::toast::error("当前会话不可用");
            return;
        };
        if self.mock {
            if self.selected_chat == Some(chat_id) {
                for message in self.messages.iter_mut() {
                    if message.id == message_id {
                        message.contains_unread_mention = false;
                        message.unread_reactions.clear();
                    }
                }
                for message in self
                    .pinned
                    .messages
                    .iter_mut()
                    .chain(self.pinned.latest.iter_mut())
                {
                    if message.id == message_id {
                        message.contains_unread_mention = false;
                        message.unread_reactions.clear();
                    }
                }
            }
            if let Some(thread) = self.thread.as_mut() {
                if thread.root.id == message_id && thread.channel_id == chat_id {
                    thread.root.contains_unread_mention = false;
                    thread.root.unread_reactions.clear();
                }
                if thread.discussion_chat_id == chat_id {
                    for comment in &mut thread.comments {
                        if comment.id == message_id {
                            comment.contains_unread_mention = false;
                            comment.unread_reactions.clear();
                        }
                    }
                }
            }
            return;
        }
        if let Err(error) = self.send_result(
            td::view_messages(chat_id, vec![message_id], true)
                .source(td::MessageSource::messageSourceChatHistory)
                .with_extra(&format!("p0_read_message:{chat_id}:{message_id}")),
        ) {
            eprintln!("[read] 标记消息已读发送失败 chat={chat_id} message={message_id}: {error}");
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.couldn_t_queue_the_request",
            ));
        }
    }

    fn open_sender_card(&mut self, sender_id: i64, anchor: egui::Rect) {
        let is_user = sender_id > 0;
        // 用户与频道 / 群组身份的字段各取各的缓存，缺省时退回占位（点开资料页再补拉）。
        let (title, subtitle, username, photo, accent, deleted, verified, scam, premium) =
            if let Some(user) = self.users.get(&sender_id) {
                (
                    user.display(),
                    user.status_text(unix_now()).to_owned(),
                    user.username.clone().unwrap_or_default(),
                    user.photo.clone(),
                    user.accent,
                    user.deleted,
                    user.verification.is_verified,
                    user.verification.is_scam || user.verification.is_fake,
                    user.is_premium,
                )
            } else if let Some(contact) = self.contacts.iter().find(|c| c.id == sender_id) {
                // users 缓存缺条目（示例数据 / 联系人列表先到）时用通讯录行兜底。
                (
                    contact.name.clone(),
                    contact.status.clone(),
                    contact.username.clone().unwrap_or_default(),
                    contact.photo.clone(),
                    contact.accent,
                    false,
                    false,
                    false,
                    false,
                )
            } else if let Some(chat) = self.chats.get(sender_id) {
                (
                    chat.title.clone(),
                    chat.status_text.clone(),
                    String::new(),
                    chat.photo.clone(),
                    chat.accent,
                    chat.deleted,
                    chat.verified,
                    chat.scam || chat.fake,
                    false,
                )
            } else {
                (
                    if is_user {
                        crate::i18n::tr_named(
                            "own.appdata.user_sender_id",
                            &[("sender_id", &sender_id.to_string())],
                        )
                    } else {
                        crate::i18n::tr_named(
                            "own.appdata.chat_sender_id",
                            &[("sender_id", &sender_id.to_string())],
                        )
                    },
                    String::new(),
                    String::new(),
                    None,
                    sender_id.rem_euclid(8) as u8,
                    false,
                    false,
                    false,
                    false,
                )
            };
        // @ 提及：普通用户有用户名就 @用户名，否则用显示名（空格折成下划线）；频道 / 群组
        // 没有公开用户名缓存时不允许提及（样要求 supergroup.username）。
        let mention_text = if is_user {
            let handle = if username.trim().is_empty() {
                title.split_whitespace().collect::<Vec<_>>().join("_")
            } else {
                username.trim_start_matches('@').to_owned()
            };
            (!handle.is_empty()).then(|| format!("@{handle} "))
        } else {
            None
        };
        let profile_label = if is_user {
            crate::i18n::tr_owned("own.common.view_profile")
        } else if self
            .chats
            .get(sender_id)
            .is_some_and(|chat| chat.kind == crate::store::models::ChatKind::Channel)
        {
            crate::i18n::tr_owned("OpenChannel")
        } else {
            crate::i18n::tr_owned("OpenGroup")
        };
        self.sender_card = Some(crate::ui::overlays::account_menu::SenderCardData {
            title,
            subtitle,
            username,
            id_text: sender_id.to_string(),
            bio: String::new(),
            photo,
            accent,
            deleted,
            verified,
            scam,
            premium,
            can_mention: mention_text.is_some(),
            mention_text: mention_text.unwrap_or_default(),
            profile_label,
        });
        self.sender_card_anchor = Some(anchor);
        self.sender_card_just_opened = true;
    }

    /// 点击消息发送者头像 / 名称：直接打开资料页。
    ///
    /// sender_id 约定同 MessageView::sender_id：正数 = 用户，负数 = 频道 / 群组身份。
    pub(crate) fn open_sender_profile(&mut self, sender_id: i64) {
        // 点资料卡外面的头像 / 名称进入资料页时，卡片本身要一起收起。
        self.sender_card = None;
        if sender_id > 0 {
            self.open_profile_by_user_id(sender_id);
        } else if sender_id < 0 {
            self.open_profile_by_chat_id(sender_id);
        }
    }

    /// 点击 `messageGift` 礼物消息：从消息内容构造普通礼物 `GiftTile`，复用资料页的
    /// 礼物详情弹窗（`components::gift::detail_dialog`）。弹窗本身只读，不发送请求。
    pub(crate) fn open_message_gift(&mut self, message_id: i64, ctx: &eframe::egui::Context) {
        let Some(message) = self.viewer_message(message_id) else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_gift_message_is_no_longer_available",
            ));
            return;
        };
        let crate::store::message::MessageContent::Service(svc) = &message.content else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_gift_message_is_no_longer_available",
            ));
            return;
        };
        let Some(mut gift) = crate::store::profile::gift_tile_from_message(&svc.data, message.date)
        else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_gift_message_is_no_longer_available",
            ));
            return;
        };
        if gift.received_gift_id.is_empty() {
            gift.received_gift_id = format!("message-gift-{message_id}");
        }
        let accent = self
            .users
            .get(&message.sender_id)
            .map(|user| user.accent)
            .unwrap_or(0);
        gift.sender = Some(crate::store::profile::GiftParty {
            name: message.sender.clone(),
            photo: message.sender_photo.clone(),
            accent,
            deleted: message.sender_deleted,
        });
        ctx.data_mut(|data| {
            data.insert_temp(
                eframe::egui::Id::unique("tdeeeg-message-gift-detail"),
                Some(gift),
            );
        });
        ctx.request_repaint();
    }

    pub(crate) fn handle_message_ui_event(
        &mut self,
        event: crate::ui::pages::message::MessageUiEvent,
        ctx: &eframe::egui::Context,
    ) {
        match event {
            crate::ui::pages::message::MessageUiEvent::RemoveTranslation(message_id) => {
                if let Some(chat_id) = self.selected_chat {
                    self.chat_actions.remove_translation(chat_id, message_id);
                }
            }
            crate::ui::pages::message::MessageUiEvent::CalibrateTranslation(message_id) => {
                self.ai_calibrate_message(message_id);
            }
            crate::ui::pages::message::MessageUiEvent::Summary(message_id) => {
                self.on_summary_click(message_id);
            }
            crate::ui::pages::message::MessageUiEvent::OpenLink(target) => {
                self.open_link(ctx, &target)
            }
            crate::ui::pages::message::MessageUiEvent::OpenInstantView { url, title } => {
                // 即时预览复用 Mini App 的 WebView 窗口；地址不合规 / 后端不可用时回退浏览器。
                let avatar_chat_id = self.context_chat_id_for_avatar();
                self.open_web_page_in_miniapp(&url, &title, &url, avatar_chat_id);
            }
            crate::ui::pages::message::MessageUiEvent::LinkEntityMenu { url, anchor } => {
                self.p0_ui.open_link_entity_menu(ctx, url, anchor);
            }
            crate::ui::pages::message::MessageUiEvent::QuoteText {
                message_id,
                text,
                position,
            } => {
                self.composer_start_quote_reply(message_id, text, position);
            }
            crate::ui::pages::message::MessageUiEvent::JumpTo(id) => {
                // 评论线程里点引用块：目标就在线程里（根帖或已加载评论）→ 线程自己滚过去。
                // 引用根帖时 id 是讨论组里的线程根消息 id，映射回频道根帖的 id。
                if let Some(thread) = self.thread.as_mut() {
                    let target = if id == thread.thread_id {
                        thread.root.id
                    } else {
                        id
                    };
                    if target != 0
                        && (target == thread.root.id
                            || thread.comments.iter().any(|msg| msg.id == target))
                    {
                        thread.scroll_to_message = Some(target);
                        return;
                    }
                }
                self.jump_to_message(id)
            }
            crate::ui::pages::message::MessageUiEvent::OpenChat(id) => {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Forward,
                    move |app| app.open_chat(id),
                );
            }
            crate::ui::pages::message::MessageUiEvent::OpenComments(message_id) => {
                self.request_open_comment_thread(message_id)
            }
            crate::ui::pages::message::MessageUiEvent::SenderCard { sender_id, anchor } => {
                self.open_sender_card(sender_id, anchor)
            }
            crate::ui::pages::message::MessageUiEvent::SenderProfile { sender_id } => {
                self.open_sender_profile(sender_id)
            }
            crate::ui::pages::message::MessageUiEvent::Reaction {
                message_id,
                reaction,
            } => {
                self.set_message_reaction(message_id, &reaction);
                self.record_emoji_used(&reaction);
            }
            crate::ui::pages::message::MessageUiEvent::MarkRead { message_id } => {
                self.mark_message_read(message_id);
            }
            crate::ui::pages::message::MessageUiEvent::AddReaction { message_id, anchor } => {
                self.open_reaction_picker(message_id, anchor);
            }
            crate::ui::pages::message::MessageUiEvent::PollVote {
                message_id,
                option_ids,
            } => {
                let Some(chat_id) = self.selected_chat else {
                    return;
                };
                if let Err(error) = self.vote_poll(chat_id, message_id, option_ids) {
                    crate::ui::components::toast::error(error);
                }
            }
            crate::ui::pages::message::MessageUiEvent::PollOptionMenu {
                message_id,
                option_id,
                option_index,
                position,
            } => {
                let Some(chat_id) = self.selected_chat else {
                    return;
                };
                self.request_poll_option_menu(PollOptionMenuRequest {
                    chat_id,
                    message_id,
                    option_id,
                    option_index,
                    position,
                });
            }
            crate::ui::pages::message::MessageUiEvent::ChecklistTask {
                message_id,
                task_id,
                done,
            } => {
                // 权限（转发 / Premium / can_mark_tasks_as_done）与 TDLib 上报都在
                // `mark_checklist_task` 里统一处理，这里只转发事件。
                self.mark_checklist_task(message_id, task_id, done);
            }
            crate::ui::pages::message::MessageUiEvent::Retry(id) => {
                let Some(chat_id) = self.selected_chat else {
                    return;
                };
                let _ = self.queue.push(
                    format!("resend_message:{chat_id}:{id}"),
                    Priority::High,
                    td::resend_messages(chat_id, vec![id], 0),
                );
                if let Some(message) = self.messages.iter_mut().find(|message| message.id == id) {
                    message.sending = crate::store::message::SendingState::Sending;
                }
            }
            crate::ui::pages::message::MessageUiEvent::TonTransferTransaction {
                transaction_id,
            } => {
                if transaction_id.trim().is_empty() {
                    return;
                }
                let _ = self.queue.push(
                    format!("ton_tx:{transaction_id}"),
                    Priority::Normal,
                    td::get_ton_wallet_transaction(transaction_id),
                );
            }
            crate::ui::pages::message::MessageUiEvent::PollMedia {
                message_id,
                file_id,
                playable,
            } => {
                // 投票卡里的媒体不是消息级媒体，查看器按 file_id 直接打开：
                // 图片进图片查看器，视频 / 动图进播放器（与消息媒体同一套查看器）。
                self.open_poll_media(message_id, file_id, playable);
            }
            crate::ui::pages::message::MessageUiEvent::InlineKeyboard { message_id, button } => {
                let Some(chat_id) = self.selected_chat else {
                    return;
                };
                if button.kind == "inlineKeyboardButtonTypeWebApp" {
                    // Web App 按钮：走 openWebApp（TDLib 换出带 initData 的 URL + launch_id），
                    // 不能当普通链接丢给系统浏览器。
                    let url = button.url.clone().unwrap_or_default();
                    self.miniapp_open_web_app_button(message_id, &button.text, &url);
                } else if let Some(url) = button.url.as_ref().filter(|url| !url.trim().is_empty()) {
                    // 内联键盘的 URL 按钮也可能指向 t.me / tg://：统一交给内部链接解析。
                    self.open_link(ctx, url);
                } else if let Some(text) = button.copy_text.as_ref() {
                    self.pending_clipboard = Some((button.text.clone(), text.clone()));
                } else if button.callback_data.is_some()
                    || matches!(
                        button.kind.as_str(),
                        "inlineKeyboardButtonTypeCallbackWithPassword"
                            | "inlineKeyboardButtonTypeCallbackGame"
                    )
                {
                    // 回调按钮的标准结果（Toast / Alert / URL / 错误）统一在
                    // app/bot_callback.rs 收口，避免这里只发请求不回提示。
                    self.request_bot_callback(chat_id, message_id, &button);
                } else if button.user_id > 0 {
                    if let Some(contact) = self
                        .contacts
                        .iter()
                        .find(|contact| contact.id == button.user_id)
                    {
                        self.open_profile(crate::store::profile::for_contact(contact));
                    } else {
                        let _ = self.queue.push(
                            format!("inline_user:{}", button.user_id),
                            Priority::Normal,
                            td::get_user(button.user_id),
                        );
                        crate::ui::components::toast::info("正在加载用户资料");
                    }
                }
            }
            crate::ui::pages::message::MessageUiEvent::WallpaperAction {
                message_id,
                chat_id,
                button,
            } => {
                // 卡片按钮 → 全屏预览 / 移除确认；语义判定与第二层防御都在
                // `wallpaper::handle_wallpaper_action` 里（见 V1）。
                self.handle_wallpaper_action(message_id, chat_id, button, ctx);
            }
            crate::ui::pages::message::MessageUiEvent::ServicePhoto { message_id } => {
                self.open_service_photo(message_id);
            }
            crate::ui::pages::message::MessageUiEvent::GiftOpen { message_id } => {
                self.open_message_gift(message_id, ctx);
            }
        }
    }
}

impl App {
    fn poll_option_menu_data(
        &self,
        request: &PollOptionMenuRequest,
    ) -> Option<(
        i32,
        String,
        String,
        crate::ui::pages::message::actions::PollOptionMenuRights,
    )> {
        let poll = self.current_poll(request.message_id)?;
        let option = poll.options.iter().find(|option| {
            if request.option_id.is_empty() {
                option.index == request.option_index
            } else {
                option.id == request.option_id
            }
        })?;
        let props = self
            .poll_option_props
            .get(&(request.chat_id, request.message_id, option.id.clone()))
            .copied()
            .unwrap_or_default();
        let voted = poll.options.iter().any(|option| option.chosen);
        let rights = crate::ui::pages::message::actions::PollOptionMenuRights {
            can_vote: crate::store::message::poll_can_vote(poll, request.message_id) && !voted,
            can_retract: crate::store::message::poll_can_retract(poll, request.message_id),
            can_reply: !option.id.is_empty() && props.can_reply(),
            can_copy: !option.text.trim().is_empty(),
        };
        Some((option.index, option.id.clone(), option.text.clone(), rights))
    }

    pub(super) fn request_poll_option_menu(&mut self, request: PollOptionMenuRequest) {
        if request.option_id.is_empty()
            || self.mock
            || self.poll_option_props.contains_key(&(
                request.chat_id,
                request.message_id,
                request.option_id.clone(),
            ))
        {
            self.pending_poll_option_menu = Some(request);
            return;
        }
        let extra = format!(
            "poll_option_props:{}:{}:{}",
            request.chat_id, request.message_id, request.option_index
        );
        if let Some(pending) = self.pending_poll_option_requests.get_mut(&extra) {
            *pending = request;
            return;
        }
        self.pending_poll_option_requests
            .insert(extra.clone(), request.clone());
        if !self.queue.push(
            extra.clone(),
            Priority::High,
            td::get_poll_option_properties(request.chat_id, request.message_id, request.option_id)
                .with_extra(&extra),
        ) {
            self.pending_poll_option_requests.remove(&extra);
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.couldn_t_queue_the_request",
            ));
        }
    }

    pub(super) fn open_poll_option_menu(
        &mut self,
        ctx: &egui::Context,
        request: PollOptionMenuRequest,
    ) {
        let Some((index, option_id, option_text, rights)) = self.poll_option_menu_data(&request)
        else {
            return;
        };
        self.p0_ui.open_poll_option_menu(
            ctx,
            request.message_id,
            index,
            option_id,
            option_text,
            rights,
            request.position,
        );
    }
}
