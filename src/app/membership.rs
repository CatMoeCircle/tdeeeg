//! 会话底部「加入 / 静音」条的业务接线。
//!
//! 判断逻辑在 `store::membership`（纯函数），绘制在 `ui::pages::message::membership_bar`；
//! 本模块负责：打开会话时惰性拉 `supergroup` / `basicGroup` / `supergroupFullInfo`、
//! 把缓存投影成底栏数据、发 `joinChat` / 静音开关、以及 `chatJoinResult*` 回包与错误
//! 收敛。

use super::*;
use crate::store::membership::BarKind;
use crate::tdlib::api::td_api as td;
use crate::ui::pages::message::membership_bar::{
    BarAction, BarCenter, BarData, PillAction, SideAction,
};

impl App {
    /// 打开会话时按需拉成员信息。
    ///
    /// `chat` 对象里没有成员状态：频道 / 群组的 `status` 在 `supergroup` / `basicGroup`
    /// 对象上，讨论组 / 频道私聊的会话 id 在 `supergroupFullInfo` 上。
    /// 请求走调度器（同 key 在飞时自动去重），缓存到了就不再发。
    pub(super) fn request_membership(&mut self, chat_id: i64) {
        if self.mock {
            return;
        }
        let Some((supergroup_id, basic_group_id, user_id, is_bot_chat)) =
            self.chat_by_id(chat_id).map(|item| {
                (
                    item.supergroup_id,
                    item.basic_group_id,
                    item.user_id,
                    item.kind == crate::store::models::ChatKind::Bot,
                )
            })
        else {
            return;
        };
        // 会话的 kind 可能还是 Private（user 元信息未回填），以 users 表里的 is_bot 兜底。
        let is_bot_chat = is_bot_chat
            || user_id.is_some_and(|id| self.users.get(&id).is_some_and(|user| user.is_bot));
        if let Some(id) = user_id {
            if self.user_needs_fetch(id) {
                self.request_user(id, "membership");
            }
        }
        if let Some(id) = supergroup_id {
            let need_info = self.membership.supergroup(id).is_none();
            let need_full = self
                .membership
                .supergroup(id)
                .map(|info| !info.full_loaded)
                .unwrap_or(true);
            if need_info {
                self.queue.push(
                    format!("membership_supergroup:{id}"),
                    Priority::High,
                    td::get_supergroup(id),
                );
            }
            if need_full {
                self.queue.push(
                    format!("membership_supergroup_full:{id}"),
                    Priority::High,
                    td::get_supergroup_full_info(id),
                );
            }
        }
        if let Some(id) = basic_group_id {
            if self.membership.basic_group(id).is_none() {
                self.queue.push(
                    format!("membership_basic_group:{id}"),
                    Priority::High,
                    td::get_basic_group(id),
                );
            }
            // 普通群的 Bot 命令只在 basicGroupFullInfo 里；full info 同时补成员数。
            let need_full = self
                .membership
                .basic_group(id)
                .map(|info| !info.full_loaded)
                .unwrap_or(true);
            if need_full {
                self.queue.push(
                    format!("membership_basic_group_full:{id}"),
                    Priority::High,
                    td::get_basic_group_full_info(id),
                );
            }
        }
        // 私聊 Bot 的命令来自 userFullInfo.bot_info；空会话没有消息，不会走消息元信息的
        // 壁纸补拉，所以打开会话时就请求一次。与壁纸共用去重集合，同 key 不会重复发。
        if is_bot_chat {
            if let Some(user_id) = user_id {
                if !self.user_inaccessible(user_id) && self.requested_peer_full.insert(user_id) {
                    self.queue.push(
                        format!("getUserFullInfo:{user_id}"),
                        Priority::Normal,
                        td::get_user_full_info(user_id),
                    );
                }
            }
        }
    }

    /// Bot 命令到达后确保 bot 的 `UserInfo` 在表里：头像 / 名字取不到时补一次 getUser。
    pub(super) fn ensure_bot_command_user(&mut self, bot_user_id: i64) {
        if self.user_needs_fetch(bot_user_id) {
            self.request_user(bot_user_id, "bot_commands");
        }
    }

    /// 群 full info 的 `bot_commands` 到达后，为每个 bot 补一次 `getUser`（头像 / 名字）。
    pub(super) fn request_bot_command_users(&mut self, bot_ids: Vec<i64>) {
        for bot_user_id in bot_ids {
            self.request_user(bot_user_id, "bot_commands");
        }
    }

    /// 当前会话是否可能有评论区（关联讨论组）。
    ///
    /// 频道帖子的评论条不能只看消息上的 `reply_info`：TDLib 把它同时用在评论区和
    /// 频道私信上（`messageReplyInfo` 不带 `comments` 标记），只开了私信、没有讨论组
    /// 的频道也会拿到 reply_info，点进去 `getMessageThread` 直接报「没有评论区」。
    /// 会话信息还没到 / 不是超级群时返回 true（保持消息自身判断，避免评论条闪一下消失）。
    pub(super) fn chat_has_comments(&self, chat_id: i64) -> bool {
        let Some(item) = self.chats.get(chat_id) else {
            return true;
        };
        let Some(id) = item.supergroup_id else {
            return true;
        };
        self.membership.has_comments(id).unwrap_or(true)
    }

    /// 加入成功 / 成员状态变化后重新拉一次（也是重新 覆盖缓存）。
    pub(super) fn refresh_membership(&mut self, chat_id: i64) {
        if self.mock {
            return;
        }
        let Some((supergroup_id, basic_group_id)) = self
            .chat_by_id(chat_id)
            .map(|item| (item.supergroup_id, item.basic_group_id))
        else {
            return;
        };
        if let Some(id) = supergroup_id {
            self.queue.push(
                format!("membership_supergroup:{id}"),
                Priority::High,
                td::get_supergroup(id),
            );
            self.queue.push(
                format!("membership_supergroup_full:{id}"),
                Priority::High,
                td::get_supergroup_full_info(id),
            );
        }
        if let Some(id) = basic_group_id {
            self.queue.push(
                format!("membership_basic_group:{id}"),
                Priority::High,
                td::get_basic_group(id),
            );
        }
    }

    /// 当前会话底部条的数据；`None` = 正常显示输入框。
    pub(super) fn membership_bar_data(&self, item: &ChatItem) -> Option<BarData> {
        let state = self.membership.bar_state(item)?;
        let center = match state.kind {
            BarKind::Join {
                channel,
                by_request,
            } => BarCenter::Action {
                label: join_label(channel, by_request),
                action: PillAction::Join,
            },
            BarKind::Joining => BarCenter::Progress {
                label: crate::i18n::tr("Loading", "Loading"),
            },
            BarKind::RequestSent => BarCenter::Info {
                text: crate::i18n::tr("RequestToJoinSent", "RequestToJoinSent"),
            },
            BarKind::Mute { muted } => BarCenter::Action {
                label: if muted {
                    crate::i18n::tr("ChannelUnmute", "PlayerAudioUnmute")
                } else {
                    crate::i18n::tr("ChannelMute", "Mute")
                },
                action: PillAction::ToggleMute,
            },
            // 普通群用 `DeleteThisGroup`，超级群 / 频道用 `DeleteChat`
            //（「Delete and leave」），不是禁用的加入钮。
            BarKind::Banned { basic_group } => BarCenter::Action {
                label: if basic_group {
                    crate::i18n::tr("DeleteThisGroup", "DeleteThisGroup")
                } else {
                    crate::i18n::tr("DeleteChat", "DeleteChat")
                },
                action: PillAction::DeleteChat,
            },
            BarKind::DeletedAccount => BarCenter::Action {
                label: crate::i18n::tr("DeleteThisChat", "DeleteThisChat"),
                action: PillAction::DeleteChat,
            },
            BarKind::Blocked { bot } => BarCenter::Action {
                label: if bot {
                    crate::i18n::tr("BotUnblock", "BotUnblock")
                } else {
                    crate::i18n::tr("Unblock", "Unblock")
                },
                action: PillAction::Unblock,
            },
            BarKind::Restricted { until, personal } => BarCenter::Info {
                text: restricted_text(until, personal),
            },
        };

        let mut sides = Vec::new();
        if let Some(supergroup_id) = item.supergroup_id {
            if let Some(info) = self.membership.supergroup(supergroup_id) {
                if state.sides.direct && info.direct_messages_chat_id != 0 {
                    sides.push(SideAction::DirectMessages);
                }
            }
        }
        Some(BarData { center, sides })
    }

    /// 机器人 start 链接的 START 底栏；`None` = 不需要显示。
    ///
    /// TDLib 的 `autostart=false` 只说明这次链接不能自动发送（通常是没有对话记录，
    /// 被屏蔽的机器人也会是 false）。只在该机器人会话确实还没有消息时显示 START；
    /// 会话已有历史后清掉待启动状态，不再补发。
    pub(super) fn bot_start_bar_data(&mut self, item: &ChatItem) -> Option<BarData> {
        let pending = self.pending_bot_start.as_ref()?;
        if pending.chat_id != item.id || item.user_id != Some(pending.bot_user_id) {
            return None;
        }
        if item.last_message_id != 0 || !self.messages.is_empty() {
            self.pending_bot_start = None;
            return None;
        }
        Some(BarData {
            center: BarCenter::Action {
                label: crate::i18n::tr("BotStart", "开始"),
                action: PillAction::StartBot,
            },
            sides: Vec::new(),
        })
    }

    /// 底栏点击：加入 / 静音 / 打开讨论组或频道私聊。
    pub(super) fn handle_membership_action(&mut self, chat_id: i64, action: BarAction) {
        match action {
            BarAction::Pill(PillAction::Join) => self.membership_join(chat_id),
            BarAction::Pill(PillAction::ToggleMute) => self.membership_toggle_mute(chat_id),
            BarAction::Pill(PillAction::DeleteChat) => self.membership_delete_chat(chat_id),
            BarAction::Pill(PillAction::Unblock) => self.membership_unblock(chat_id),
            BarAction::Pill(PillAction::StartBot) => self.bot_start_clicked(chat_id),
            BarAction::Side(side) => {
                let target = self.membership_side_chat(chat_id, side);
                self.open_membership_chat(target);
            }
        }
    }

    /// 侧键要打开的会话 id（频道私聊来自 supergroupFullInfo）。
    fn membership_side_chat(&self, chat_id: i64, side: SideAction) -> i64 {
        let Some(item) = self.chats.get(chat_id) else {
            return 0;
        };
        let Some(info) = item
            .supergroup_id
            .and_then(|id| self.membership.supergroup(id))
        else {
            return 0;
        };
        match side {
            SideAction::DirectMessages => info.direct_messages_chat_id,
        }
    }

    /// `joinChat`：置「正在加入」→ 发请求；结果由 `chatJoinResult*` / error 分支收敛。
    pub(super) fn membership_join(&mut self, chat_id: i64) {
        if self.membership.is_joining(chat_id) {
            return;
        }
        if self.mock {
            return;
        }
        self.membership.note_join_started(chat_id, self.clock);
        self.queue.push(
            format!("join_chat:{chat_id}"),
            Priority::High,
            td::join_chat(chat_id),
        );
    }

    /// 静音 / 取消静音：复用会话列表右键菜单的同一实现。
    pub(super) fn membership_toggle_mute(&mut self, chat_id: i64) {
        let Some(item) = self.chats.get(chat_id) else {
            return;
        };
        let mute_for = if item.muted {
            0
        } else {
            super::chat_list_actions::MUTE_FOREVER
        };
        self.set_chat_muted(chat_id, mute_for);
    }

    /// 底栏「删除并退出」（与列表右键删除同一实现）：
    pub(super) fn membership_delete_chat(&mut self, chat_id: i64) {
        if self.mock {
            self.request_close_chat_after_removed(chat_id);
            return;
        }
        if let Some(item) = self.chats.get(chat_id).cloned() {
            self.delete_chat_from_list(&item);
        } else if !self.mock {
            self.send(
                td::delete_chat_history(chat_id, true, false)
                    .with_extra(&format!("chat_menu:delete:{chat_id}")),
            );
        }
        if self.selected_chat == Some(chat_id) {
            self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Back,
                move |app| app.clear_chat_for_removed(chat_id),
            );
        }
    }

    /// 底栏「取消屏蔽」：与资料页「解除屏蔽」同一实现；解除后输入框立即恢复。
    pub(super) fn membership_unblock(&mut self, chat_id: i64) {
        let Some((user_id, bot)) = self
            .chats
            .get(chat_id)
            .and_then(|item| item.user_id.map(|id| (id, item.kind == ChatKind::Bot)))
        else {
            crate::ui::components::toast::error("无法解除屏蔽：找不到用户");
            return;
        };
        self.toggle_profile_block(user_id, false);
        self.chats.set_blocked(chat_id, false);
        if bot {
            // 解除屏蔽后同时发 sendBotStartMessage。若这是机器人 start 链接打开的会话，
            // 优先使用链接携带的 start 参数，而不是空参数。
            let start_parameter = match self.pending_bot_start.take() {
                Some(pending) if pending.chat_id == chat_id => pending.start_parameter,
                other => {
                    self.pending_bot_start = other;
                    String::new()
                }
            };
            self.queue.push(
                format!("bot_start:{chat_id}"),
                Priority::High,
                td::send_bot_start_message(user_id, chat_id, start_parameter),
            );
        }
    }

    /// 打开讨论组 / 频道私聊：会话可能还不在 ChatStore 里，先拉 `getChat` 再切过去。
    pub(super) fn open_membership_chat(&mut self, chat_id: i64) {
        if chat_id == 0 {
            return;
        }
        if self.chats.get(chat_id).is_none() && !self.mock {
            self.queue.push(
                format!("getChat:{chat_id}"),
                Priority::High,
                td::get_chat(chat_id),
            );
        }
        self.request_page_transition(
            crate::ui::layout::page_transition::Direction::Forward,
            move |app| {
                app.route = Route::Chats;
                app.open_chat(chat_id);
            },
        );
    }

    /// `joinChat` 的回包（TDLib `chatJoinResult*`）。
    pub(super) fn handle_join_result(&mut self, chat_id: i64, result: &Value) {
        let kind = result
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "chatJoinResultRequestSent" => {
                self.membership.note_join_request_sent(chat_id);
                let is_channel = self
                    .chats
                    .get(chat_id)
                    .map(|item| matches!(item.kind, ChatKind::Channel))
                    .unwrap_or(false);
                let description = if is_channel {
                    crate::i18n::tr(
                        "RequestToJoinChannelSentDescription",
                        "管理员批准后你就能加入频道。",
                    )
                } else {
                    crate::i18n::tr(
                        "RequestToJoinGroupSentDescription",
                        "管理员批准后你就能加入群组。",
                    )
                };
                crate::ui::components::toast::success(description);
            }
            "chatJoinResultDeclined" => {
                self.membership.note_join_finished();
                let title = self
                    .chats
                    .get(chat_id)
                    .map(|item| item.title.clone())
                    .unwrap_or_default();
                let template =
                    crate::i18n::tr("GuardBotJoinRequestDeclined", "加入 **{0}** 的请求被拒绝");
                crate::ui::components::toast::error(
                    template.replace("**{0}**", &title).replace("{0}", &title),
                );
            }
            "chatJoinResultGuardBotApprovalRequired" => {
                // 守卫机器人 Web App 审批本客户端还没接入：不假装成功，给出明确提示。
                self.membership.note_join_finished();
                crate::ui::components::toast::warning("该频道需要通过机器人审批，暂未接入");
            }
            _ => {
                // chatJoinResultSuccess（或兼容版本的 ok）：刷新成员状态。
                self.membership.note_join_finished();
                self.refresh_membership(chat_id);
            }
        }
    }

    /// `joinChat` 失败：`INVITE_REQUEST_SENT` 视为「申请已提交」，其余按错误 toast。
    pub(super) fn handle_join_error(&mut self, chat_id: i64, message: &str) {
        self.membership.note_join_finished();
        let upper = message.to_uppercase();
        if upper.contains("INVITE_REQUEST_SENT") || upper.contains("JOIN_REQUEST_SENT") {
            self.membership.note_join_request_sent(chat_id);
            crate::ui::components::toast::success(crate::i18n::tr(
                "RequestToJoinSent",
                "RequestToJoinSent",
            ));
            return;
        }
        crate::ui::components::toast::error(format!("加入失败：{message}"));
    }

    /// 每帧一次的在途状态兜底（回包丢失时不能一直转圈）。
    pub(super) fn tick_membership(&mut self) {
        self.membership.tick(self.clock);
    }
}

/// 加入按钮文案：用 `ChannelJoin` / `GroupJoin`，审核群用 `ChannelJoinRequest`。
///
/// TDLib 的放行语言包里没有 `GroupJoin*`，`ChannelJoinRequest` 的中文是「申请加入群组」
/// （频道也会显示成群组）；所以审核态统一用名词中性的 `RequestToJoin`（请求加入）。
fn join_label(channel: bool, by_request: bool) -> String {
    if by_request {
        return crate::i18n::tr("RequestToJoin", "RequestToJoin2");
    }
    if channel {
        crate::i18n::tr("ChannelJoin", "GroupJoin")
    } else {
        crate::i18n::tr("JoinGroup", "JoinGroup")
    }
}

/// 被禁止发言的说明。
fn restricted_text(until: i64, personal: bool) -> String {
    if !personal {
        return crate::i18n::tr("GlobalSendMessageRestricted", "GlobalSendMessageRestricted");
    }
    if until <= 0 {
        return crate::i18n::tr(
            "SendMessageRestrictedForever",
            "SendMessageRestrictedForever",
        );
    }
    let date = crate::data::text::day_label(until);
    crate::i18n::tr(
        "SendMessageRestricted",
        "该群组的管理员限制了您在 {0} 之前发送消息。",
    )
    .replace("{0}", &date)
}
