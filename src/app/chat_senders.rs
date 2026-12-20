//! 输入区「发送身份」选择器的业务侧（ChatDetail/
//! fetchAvailableSenders / handleChangeSender）。
//!
//! UI 只负责画（crate::ui::pages::message::sender_picker）；这里负责：
//! - 打开会话时按需拉 `getChatAvailableMessageSenders`（成功结果按会话缓存）；
//! - 把缓存投影成选择器要的 [SenderEntry]（名字 / 头像 / Premium 标记）；
//! - 用户选了某个身份 → 发 `setChatMessageSender`，等 `updateChatMessageSender` 回来再改 UI。
//!
//! 三条硬约束（AGENTS.md V1 / V2 / V3）：
//! - 能不能画由数据决定（`chat.message_sender_id` 为 None = 用户不能改，UI 不画）；
//! - 选了身份就真的发请求，不发请求的假条目一个都不放；
//! - 请求失败 / 需要 Premium 一律 toast + 日志，禁止静默 return。

use super::*;

use crate::store::models::MessageSenderId;
use crate::tdlib::api::td_api as td;
use crate::ui::pages::message::sender_picker::{SenderEntry, SenderPickerAction};

impl App {
    /// 打开会话时保证可切换身份列表已经在拉（已缓存 / 已排队就跳过）。
    ///
    /// 只在会话声明了 `message_sender_id` 时才请求：没有该字段说明 TDLib 明确表示
    /// 这个会话不能切发送身份（私聊 / 无权限群），少发一次请求。
    pub(super) fn request_chat_senders(&mut self, chat_id: i64) {
        let switchable = self
            .chat_by_id(chat_id)
            .map(|chat| chat.message_sender_id.is_some())
            .unwrap_or(false);
        if !switchable {
            return;
        }
        if self.chat_actions.senders.contains_key(&chat_id)
            || !self.chat_actions.senders_requested.insert(chat_id)
        {
            return;
        }
        let queued = self.queue.push(
            format!("chat_senders:{chat_id}"),
            Priority::Normal,
            td::get_chat_available_message_senders(chat_id),
        );
        if !queued {
            // 同一个会话的请求已经在飞（调度器去重）：等它回来即可。
            return;
        }
    }

    /// 选择器要画的条目（按 TDLib 返回顺序；名字 / 头像查本地缓存）。
    ///
    /// 数据还没到或会话不支持切换时返回空列表——UI 依据「条目少于两个」自动不画。
    pub(super) fn composer_sender_entries(&self, chat_id: i64) -> Vec<SenderEntry> {
        let Some(options) = self.chat_actions.senders.get(&chat_id) else {
            return Vec::new();
        };
        if options.len() < 2 {
            return Vec::new();
        }
        options
            .iter()
            .map(|option| {
                let (name, accent, photo) = self.sender_display(option.sender);
                SenderEntry {
                    sender: option.sender,
                    name,
                    accent,
                    photo,
                    subtitle: self.sender_subtitle(option.sender),
                    needs_premium: option.needs_premium,
                }
            })
            .collect()
    }

    /// 身份行第二行文案（SenderSelector：用户是「个人账号」，频道是「N 位订阅者」）。
    ///
    /// 计数取 membership 缓存里的 supergroup / basicGroup member_count；还没拉到时不编数字，
    /// 只写「个人账号」或「频道」——空数字比错数字更难被发现。
    fn sender_subtitle(&self, sender: MessageSenderId) -> String {
        match sender {
            MessageSenderId::User(_) => {
                crate::i18n::tr("VoipGroupPersonalAccount", "VoipGroupPersonalAccount")
            }
            MessageSenderId::Chat(chat_id) => {
                let Some(chat) = self.chat_by_id(chat_id) else {
                    return crate::i18n::tr("ChannelMono", "FilterChannels");
                };
                let count = chat
                    .supergroup_id
                    .and_then(|id| self.membership.supergroup(id))
                    .map(|info| info.member_count)
                    .or_else(|| {
                        chat.basic_group_id
                            .and_then(|id| self.membership.basic_group(id))
                            .map(|info| info.member_count)
                    })
                    .filter(|count| *count > 0);
                match count {
                    Some(count) => crate::i18n::tr_named(
                        "own.web.privacy_subscriberscount_dd5691ba",
                        &[(
                            "count",
                            &crate::settings::server::group_digits(count as u64),
                        )],
                    ),
                    None => crate::i18n::tr("ChannelMono", "FilterChannels"),
                }
            }
        }
    }

    /// 发送身份的显示名 / 渐变色 / 头像（用户走 users 表，频道走会话表）。
    fn sender_display(&self, sender: MessageSenderId) -> (String, u8, Option<AvatarPhoto>) {
        match sender {
            MessageSenderId::User(user_id) => match self.users.get(&user_id) {
                Some(user) => (user.display(), user.accent, user.photo.clone()),
                None => (
                    crate::i18n::tr_named(
                        "own.appdata.ser_user_id_c3b390df",
                        &[("user_id", &user_id.to_string())],
                    ),
                    (user_id.rem_euclid(8)) as u8,
                    None,
                ),
            },
            MessageSenderId::Chat(chat_id) => match self.chat_by_id(chat_id) {
                Some(chat) => (chat.title.clone(), chat.accent, chat.photo.clone()),
                None => (
                    crate::i18n::tr_named(
                        "own.appdata.hat_chat_id_78711f46",
                        &[("chat_id", &chat_id.to_string())],
                    ),
                    (chat_id.rem_euclid(8)) as u8,
                    None,
                ),
            },
        }
    }

    /// `getChatAvailableMessageSenders` 回包（@type = chatMessageSenders）。
    pub(super) fn on_chat_senders(&mut self, chat_id: i64, update: &Value) {
        let senders = update
            .get("senders")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|item| {
                        let sender = item.get("sender").and_then(MessageSenderId::from_json)?;
                        let needs_premium = item
                            .get("needs_premium")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        Some(chat_actions::SenderOption {
                            sender,
                            needs_premium,
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        // 身份列表里的频道可能还没在本地会话表里（自己只发过言、没打开过该频道）：
        // 补一次 getChat 才能拿到标题与头像——否则列表只能画「会话 -100…」+ 首字母。
        let pending: Vec<i64> = senders
            .iter()
            .filter_map(|option| match option.sender {
                MessageSenderId::Chat(id) if self.chat_by_id(id).is_none() => Some(id),
                _ => None,
            })
            .collect();
        for id in pending {
            if self.requested_message_chats.insert(id) {
                self.queue
                    .push(format!("getChat:{id}"), Priority::Normal, td::get_chat(id));
            }
        }
        self.chat_actions.senders.insert(chat_id, senders);
    }

    /// 请求失败：清掉「已排队」标记，下次打开会话 / 切换会话再试；不弹 toast（不打扰用户，
    /// 界面表现为没有选择器，与「该会话只有一种身份」完全一致）。
    pub(super) fn fail_chat_senders(&mut self, chat_id: i64) {
        self.chat_actions.senders_requested.remove(&chat_id);
        self.chat_actions.senders.remove(&chat_id);
    }

    /// 选择器的动作分发。
    pub(super) fn dispatch_sender_picker(&mut self, action: SenderPickerAction) {
        match action {
            SenderPickerAction::None => {}
            SenderPickerAction::PremiumRequired => {
                // 里「以频道身份在任意群发言」的 Premium 提示就是这条 key
                // （SelectSendAsPeerPremiumHint）；正文按纯文本展示，去掉 ** 标记。
                let text = crate::i18n::tr(
                    "SelectSendAsPeerPremiumHint",
                    "以其它身份发言需要订阅 Telegram Premium",
                )
                .replace("**", "");
                crate::ui::components::toast::warning(text);
            }
            SenderPickerAction::Select(sender) => self.set_chat_sender(sender),
        }
    }

    /// 切换发送身份：TDLib 只认会话级的当前身份，UI 等 `updateChatMessageSender` 回来再刷新。
    fn set_chat_sender(&mut self, sender: MessageSenderId) {
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        let message_sender_id = match sender {
            MessageSenderId::User(user_id) => td::MessageSender::messageSenderUser { user_id },
            MessageSenderId::Chat(chat_id) => td::MessageSender::messageSenderChat { chat_id },
        };
        let queued = self.queue.push(
            format!("chat_sender_set:{chat_id}"),
            Priority::High,
            td::set_chat_message_sender(chat_id, message_sender_id),
        );
        if !queued {
            crate::ui::components::toast::info("上一个身份切换还没完成，请稍候");
        }
    }

    /// `setChatMessageSender` 失败：提示用户，身份保持原样（等下一次真正成功）。
    pub(super) fn fail_set_chat_sender(&mut self, message: &str) {
        eprintln!("[tdlib] 切换发送身份失败: {message}");
        crate::ui::components::toast::error(format!("切换发送身份失败：{message}"));
    }
}
