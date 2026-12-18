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
        let Some((supergroup_id, basic_group_id)) = self
            .chat_by_id(chat_id)
            .map(|item| (item.supergroup_id, item.basic_group_id))
        else {
            return;
        };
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
                label: crate::i18n::tr("Loading", "加载中…"),
            },
            BarKind::RequestSent => BarCenter::Info {
                text: crate::i18n::tr("RequestToJoinSent", "加入请求已发送"),
            },
            BarKind::Mute { muted } => BarCenter::Action {
                label: if muted {
                    crate::i18n::tr("ChannelUnmute", "取消静音")
                } else {
                    crate::i18n::tr("ChannelMute", "静音")
                },
                action: PillAction::ToggleMute,
            },
            // 普通群用 `DeleteThisGroup`，超级群 / 频道用 `DeleteChat`
            //（「Delete and leave」），不是禁用的加入钮。
            BarKind::Banned { basic_group } => BarCenter::Action {
                label: if basic_group {
                    crate::i18n::tr("DeleteThisGroup", "删除群组")
                } else {
                    crate::i18n::tr("DeleteChat", "删除并退出")
                },
                action: PillAction::DeleteChat,
            },
            BarKind::DeletedAccount => BarCenter::Action {
                label: crate::i18n::tr("DeleteThisChat", "删除此次聊天"),
                action: PillAction::DeleteChat,
            },
            BarKind::Blocked { bot } => BarCenter::Action {
                label: if bot {
                    crate::i18n::tr("BotUnblock", "重新启用")
                } else {
                    crate::i18n::tr("Unblock", "取消屏蔽用户")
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

    /// 底栏点击：加入 / 静音 / 打开讨论组或频道私聊。
    pub(super) fn handle_membership_action(&mut self, chat_id: i64, action: BarAction) {
        match action {
            BarAction::Pill(PillAction::Join) => self.membership_join(chat_id),
            BarAction::Pill(PillAction::ToggleMute) => self.membership_toggle_mute(chat_id),
            BarAction::Pill(PillAction::DeleteChat) => self.membership_delete_chat(chat_id),
            BarAction::Pill(PillAction::Unblock) => self.membership_unblock(chat_id),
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
        if let Some(item) = self.chats.get(chat_id).cloned() {
            self.delete_chat_from_list(&item);
        } else if !self.mock {
            self.send(
                td::delete_chat_history(chat_id, true, false)
                    .with_extra(&format!("chat_menu:delete:{chat_id}")),
            );
        }
        if self.selected_chat == Some(chat_id) {
            self.selected_chat = None;
            self.messages.clear();
            self.messages_loaded = false;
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
            // 解除屏蔽后同时发 sendBotStartMessage。
            self.queue.push(
                format!("bot_start:{chat_id}"),
                Priority::High,
                td::send_bot_start_message(user_id, chat_id, String::new()),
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
        self.route = Route::Chats;
        self.open_chat(chat_id);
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
                "加入请求已发送",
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
        return crate::i18n::tr("RequestToJoin", "请求加入");
    }
    if channel {
        crate::i18n::tr("ChannelJoin", "加入")
    } else {
        crate::i18n::tr("JoinGroup", "加入群组")
    }
}

/// 被禁止发言的说明。
fn restricted_text(until: i64, personal: bool) -> String {
    if !personal {
        return crate::i18n::tr("GlobalSendMessageRestricted", "此群组不允许发送消息。");
    }
    if until <= 0 {
        return crate::i18n::tr(
            "SendMessageRestrictedForever",
            "此群组的管理员已限制您发送消息。",
        );
    }
    let date = crate::data::text::day_label(until);
    crate::i18n::tr(
        "SendMessageRestricted",
        "该群组的管理员限制了您在 {0} 之前发送消息。",
    )
    .replace("{0}", &date)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn app_with_channel(chat_id: i64, supergroup_id: i64, status: Value, extra: Value) -> App {
        let mut app = App::new_headless();
        let mut chat = ChatItem {
            id: chat_id,
            title: "频道".to_owned(),
            kind: ChatKind::Channel,
            supergroup_id: Some(supergroup_id),
            ..ChatItem::default()
        };
        if extra.get("muted").and_then(Value::as_bool).unwrap_or(false) {
            chat.muted = true;
        }
        app.chats.insert(chat);
        let mut supergroup = json!({
            "id": supergroup_id,
            "status": status,
            "is_channel": true,
            "has_linked_chat": true,
            "has_direct_messages_group": true,
        });
        if let (Value::Object(base), Value::Object(more)) = (&mut supergroup, &extra) {
            for (key, value) in more {
                base.insert(key.clone(), value.clone());
            }
        }
        app.membership.apply_supergroup(&supergroup);
        app
    }

    #[test]
    fn bar_data_maps_join_state_to_action_without_sides() {
        let app = app_with_channel(7, 3, json!({ "@type": "chatMemberStatusLeft" }), json!({}));
        let item = app.chats.get(7).cloned().unwrap();
        let bar = app.membership_bar_data(&item).expect("join 状态应有底栏");
        assert!(matches!(
            bar.center,
            BarCenter::Action {
                action: PillAction::Join,
                ..
            }
        ));
        // full info 还没到：私信侧键不出现
        assert!(bar.sides.is_empty());
    }

    #[test]
    fn bar_data_maps_joined_channel_to_mute_with_direct_side() {
        let mut app = app_with_channel(
            7,
            3,
            json!({ "@type": "chatMemberStatusMember" }),
            json!({ "muted": true }),
        );
        app.membership.apply_supergroup_full(
            3,
            &json!({ "direct_messages_chat_id": 43, "linked_chat_id": 42 }),
        );
        let item = app.chats.get(7).cloned().unwrap();
        let bar = app.membership_bar_data(&item).expect("只读频道应有静音栏");
        match bar.center {
            BarCenter::Action {
                action: PillAction::ToggleMute,
                ref label,
            } => {
                let upper = label.to_uppercase();
                assert!(
                    label.contains("取消静音") || upper.contains("UNMUTE"),
                    "{label}"
                );
            }
            other => panic!("expected mute action, got {other:?}"),
        }
        assert_eq!(bar.sides, vec![SideAction::DirectMessages]);
        // 侧键解析：私信会话 id 来自 full info
        assert_eq!(app.membership_side_chat(7, SideAction::DirectMessages), 43);
    }

    #[test]
    fn join_result_request_sent_clears_joining() {
        let mut app = app_with_channel(
            7,
            3,
            json!({ "@type": "chatMemberStatusLeft" }),
            json!({ "join_by_request": true }),
        );
        app.membership.note_join_started(7, 0.0);
        app.handle_join_result(7, &json!({ "@type": "chatJoinResultRequestSent" }));
        assert!(!app.membership.is_joining(7));
        assert!(app.membership.request_sent(7));
    }

    #[test]
    fn join_error_with_invite_request_sent_marks_request() {
        let mut app = app_with_channel(
            7,
            3,
            json!({ "@type": "chatMemberStatusLeft" }),
            json!({ "join_by_request": true }),
        );
        app.membership.note_join_started(7, 0.0);
        app.handle_join_error(7, "INVITE_REQUEST_SENT");
        assert!(app.membership.request_sent(7));
    }

    fn app_with_private(chat_id: i64, blocked: bool, deleted: bool, bot: bool) -> App {
        let mut app = App::new_headless();
        app.chats.insert(crate::store::models::ChatItem {
            id: chat_id,
            title: if deleted {
                "已注销账户".to_owned()
            } else {
                "用户".to_owned()
            },
            kind: if bot {
                crate::store::models::ChatKind::Bot
            } else {
                crate::store::models::ChatKind::Private
            },
            user_id: Some(9),
            deleted,
            blocked,
            ..crate::store::models::ChatItem::default()
        });
        app
    }

    #[test]
    fn deleted_account_bar_uses_delete_this_chat_key() {
        let app = app_with_private(7, false, true, false);
        let item = app.chats.get(7).cloned().unwrap();
        let bar = app.membership_bar_data(&item).expect("已注销账号应有底栏");
        match bar.center {
            BarCenter::Action { action, ref label } => {
                assert_eq!(action, PillAction::DeleteChat);
                let upper = label.to_uppercase();
                assert!(
                    label.contains("删除此次聊天") || upper.contains("DELETE THIS CHAT"),
                    "{label}"
                );
            }
            other => panic!("expected delete action, got {other:?}"),
        }
    }

    #[test]
    fn blocked_private_bar_uses_unblock_key() {
        let app = app_with_private(7, true, false, false);
        let item = app.chats.get(7).cloned().unwrap();
        let bar = app.membership_bar_data(&item).expect("已屏蔽会话应有底栏");
        match bar.center {
            BarCenter::Action { action, ref label } => {
                assert_eq!(action, PillAction::Unblock);
                let upper = label.to_uppercase();
                assert!(
                    label.contains("取消屏蔽用户") || upper.contains("UNBLOCK"),
                    "{label}"
                );
            }
            other => panic!("expected unblock action, got {other:?}"),
        }
    }

    #[test]
    fn blocked_bot_bar_uses_bot_unblock_key() {
        let app = app_with_private(7, true, false, true);
        let item = app.chats.get(7).cloned().unwrap();
        let bar = app
            .membership_bar_data(&item)
            .expect("已屏蔽机器人应有底栏");
        match bar.center {
            BarCenter::Action { action, ref label } => {
                assert_eq!(action, PillAction::Unblock);
                let upper = label.to_uppercase();
                assert!(
                    label.contains("重新启用") || upper.contains("RESTART"),
                    "{label}"
                );
            }
            other => panic!("expected bot unblock action, got {other:?}"),
        }
    }

    #[test]
    fn unblock_action_clears_local_block_flag() {
        let mut app = app_with_private(7, true, false, false);
        app.membership_unblock(7);
        assert!(!app.chats.get(7).expect("chat").blocked);
    }
}
