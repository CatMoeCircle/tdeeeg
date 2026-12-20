//! 消息卡片右上角成员标签的 TDLib 接线。
//!
//! 每个群只取一次当前管理员 / 成员标签：
//! - 超级群：`getChatAdministrators`；普通成员的标签由消息自带 `sender_tag` 提供。
//! - 普通群：`getBasicGroupFullInfo`；普通群的消息通常不带 `sender_tag`，必须读成员表。
//! - 匿名管理员：消息的 `author_signature`（或通用「管理员」）走进同一个右上角标签槽。
//!
//! 回包进入账户级 `MemberTagCache`，当前消息区再经消息元信息刷新把标签写进 MessageView。

use serde_json::Value;

use super::App;
use crate::store::member_tags::{resolve_member_tag, ChatMemberTags};
use crate::store::models::{ChatKind, MessageView};
use crate::tdlib::api::td_api as td;
use crate::tdlib::api::TdRequest;
use crate::tdlib::queue::Priority;

impl App {
    /// 打开群会话时按需请求一次成员标签数据；频道 / 私聊不请求。
    pub(super) fn request_member_tags(&mut self, chat_id: i64) {
        let Some(item) = self.chat_by_id(chat_id) else {
            return;
        };
        if item.kind != ChatKind::Group {
            return;
        }
        let supergroup_id = item.supergroup_id;
        let basic_group_id = item.basic_group_id;
        #[cfg(feature = "demo")]
        if let Some(tags) = crate::store::mock::mock_member_tags(chat_id) {
            if self.member_tags.request_once(chat_id) {
                self.member_tags.insert(chat_id, tags);
                self.rebuild_message_senders();
            }
            return;
        }
        if !self.member_tags.request_once(chat_id) {
            return;
        }
        let (key, request): (String, TdRequest) = if supergroup_id.is_some() {
            (
                format!("member_tags:admins:{chat_id}"),
                td::get_chat_administrators(chat_id).into(),
            )
        } else if let Some(basic_group_id) = basic_group_id {
            (
                format!("member_tags:basic:{chat_id}"),
                td::get_basic_group_full_info(basic_group_id).into(),
            )
        } else {
            return;
        };
        let _ = self.queue.push(key, Priority::Normal, request);
    }

    /// `member_tags:*` 回包。返回 true 表示本次回包已被这里消费。
    pub(super) fn handle_member_tags_response(
        &mut self,
        kind: &str,
        extra: &str,
        update: &Value,
    ) -> bool {
        let Some(rest) = extra.strip_prefix("member_tags:") else {
            return false;
        };
        let Some((scope, chat_id)) = rest.split_once(':') else {
            return false;
        };
        let Ok(chat_id) = chat_id.parse::<i64>() else {
            return false;
        };
        if kind == "error" {
            let message = update
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            eprintln!("[tdlib] 读取群成员标签失败 chat={chat_id}: {message}");
            return true;
        }
        let tags = match (scope, kind) {
            ("admins", "chatAdministrators") => {
                Some(ChatMemberTags::from_chat_administrators(update))
            }
            ("basic", "basicGroupFullInfo") => Some(ChatMemberTags::from_basic_group_full(update)),
            _ => None,
        };
        if let Some(tags) = tags {
            self.member_tags.insert(chat_id, tags);
            let thread_chat = self.thread.as_ref().map(|thread| thread.discussion_chat_id);
            if self.selected_chat == Some(chat_id) || thread_chat == Some(chat_id) {
                // 管理员身份可能把已经显示出来的普通成员标签升级成彩色胶囊。
                self.rebuild_message_senders();
            }
        }
        true
    }
}

/// 把解析出的成员标签写回消息（主消息区、置顶列表、评论线程共用同一判定）。
pub(super) fn apply_member_tag(
    message: &mut MessageView,
    chat_id: i64,
    kind: ChatKind,
    tags: Option<&ChatMemberTags>,
) {
    let author_signature = (!message.channel_post && message.forward.is_none())
        .then_some(message.signature.as_deref())
        .flatten();
    message.member_tag = resolve_member_tag(
        kind,
        chat_id,
        message.outgoing,
        message.channel_post,
        message.sender_chat,
        message.sender_id,
        &message.sender_tag,
        author_signature,
        tags,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anonymous_group_signature_reaches_member_tag() {
        let mut message = MessageView {
            sender_chat: true,
            sender_id: 100,
            signature: Some("值班管理".to_owned()),
            ..MessageView::default()
        };
        apply_member_tag(&mut message, 100, ChatKind::Group, None);
        assert_eq!(
            message.member_tag,
            Some(crate::store::member_tags::MemberTag {
                text: "值班管理".to_owned(),
                rank: crate::store::member_tags::MemberTagRank::Member,
            })
        );
    }
}
