//! 开发者调试「复制原始 JSON」：向 TDLib 要原始对象，回复后写剪贴板。
//!
//! 菜单项不信任本地解析后的
//! 视图模型，而是按对象类型发 getChat / getUser / getUserFullInfo / getSecretChat /
//! getSupergroup / getSupergroupFullInfo / getBasicGroup / getBasicGroupFullInfo / getMessage，
//! 收到回复后 pretty-print 复制。
//!
//! 剪贴板只能在 UI 上下文里写，所以回复先暂存在 App::pending_clipboard，
//! 由 egui_ui 的帧循环在下一帧写进剪贴板并 toast。

use super::*;

use crate::tdlib::api::{td_api as td, TdRequest};

/// 可以复制的 TDLib 原始对象。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopyJsonTarget {
    Chat(i64),
    User(i64),
    UserFull(i64),
    SecretChat(i32),
    Supergroup(i64),
    SupergroupFull(i64),
    BasicGroup(i64),
    BasicGroupFull(i64),
    Message { chat_id: i64, message_id: i64 },
}

impl CopyJsonTarget {
    /// @extra 里的稳定 id（纯 ASCII、无空格）：`debug_copy_json:<id>`。
    ///
    /// 菜单展示文案带空格（"chat JSON"），不能直接拼进 @extra —— 回包侧靠这个 id
    /// 反查 toast 文案，否则「已复制」前面会冒出整串展示名。
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Chat(_) => "chat",
            Self::User(_) => "user",
            Self::UserFull(_) => "userFullInfo",
            Self::SecretChat(_) => "secretChat",
            Self::Supergroup(_) => "supergroup",
            Self::SupergroupFull(_) => "supergroupFullInfo",
            Self::BasicGroup(_) => "basicGroup",
            Self::BasicGroupFull(_) => "basicGroupFullInfo",
            Self::Message { .. } => "message",
        }
    }

    /// 回包侧：`debug_copy_json:` 后的 id → 展示名（toast「xxx 已复制」）。
    pub(crate) fn caption_for_id(id: &str) -> Option<&'static str> {
        Some(match id {
            "chat" => "chat JSON",
            "user" => "user JSON",
            "userFullInfo" => "userFullInfo JSON",
            "secretChat" => "secretChat JSON",
            "supergroup" => "supergroup JSON",
            "supergroupFullInfo" => "supergroupFullInfo JSON",
            "basicGroup" => "basicGroup JSON",
            "basicGroupFullInfo" => "basicGroupFullInfo JSON",
            "message" => "message JSON",
            _ => return None,
        })
    }

    /// 对应的 TDLib 方法（参数）。
    fn request(self) -> TdRequest {
        match self {
            Self::Chat(chat_id) => TdRequest::from(td::get_chat(chat_id)),
            Self::User(user_id) => TdRequest::from(td::get_user(user_id)),
            Self::UserFull(user_id) => TdRequest::from(td::get_user_full_info(user_id)),
            Self::SecretChat(secret_chat_id) => {
                TdRequest::from(td::get_secret_chat(secret_chat_id))
            }
            Self::Supergroup(supergroup_id) => TdRequest::from(td::get_supergroup(supergroup_id)),
            Self::SupergroupFull(supergroup_id) => {
                TdRequest::from(td::get_supergroup_full_info(supergroup_id))
            }
            Self::BasicGroup(basic_group_id) => {
                TdRequest::from(td::get_basic_group(basic_group_id))
            }
            Self::BasicGroupFull(basic_group_id) => {
                TdRequest::from(td::get_basic_group_full_info(basic_group_id))
            }
            Self::Message {
                chat_id,
                message_id,
            } => TdRequest::from(td::get_message(chat_id, message_id)),
        }
    }
}

impl App {
    /// 请求一个 TDLib 原始对象；回复到达后由 handle_update 交给剪贴板。
    pub(crate) fn request_copy_json(&mut self, target: CopyJsonTarget) {
        if self.mock {
            crate::ui::components::toast::warning("示例数据没有 TDLib 原始 JSON");
            return;
        }
        let key = format!("debug_copy_json:{}", target.id());
        let _ = self.queue.push(key, Priority::High, target.request());
    }

    /// 收下 TDLib 回复：去掉 @extra 后 pretty-print，等 Root 写剪贴板。
    pub(super) fn note_copy_json_reply(&mut self, id: &str, update: &Value) {
        let mut object = update.clone();
        if let Some(map) = object.as_object_mut() {
            map.remove("@extra");
        }
        let text = serde_json::to_string_pretty(&object).unwrap_or_else(|_| object.to_string());
        let caption = CopyJsonTarget::caption_for_id(id).unwrap_or(id);
        self.pending_clipboard = Some((caption.to_string(), text));
    }

    /// Root 每帧取一次待写剪贴板的内容（(对象名, JSON 文本)）。
    pub(crate) fn take_pending_clipboard(&mut self) -> Option<(String, String)> {
        self.pending_clipboard.take()
    }
}

#[cfg(test)]
mod tests {
    use super::CopyJsonTarget;

    /// 每个目标都要能从 @extra id 反查回展示文案（复制成功提示依赖这条链路）。
    #[test]
    fn every_target_round_trips_through_its_request_id() {
        let targets = [
            (CopyJsonTarget::Chat(1), "chat", "chat JSON"),
            (CopyJsonTarget::User(2), "user", "user JSON"),
            (
                CopyJsonTarget::UserFull(2),
                "userFullInfo",
                "userFullInfo JSON",
            ),
            (
                CopyJsonTarget::SecretChat(3),
                "secretChat",
                "secretChat JSON",
            ),
            (
                CopyJsonTarget::Supergroup(4),
                "supergroup",
                "supergroup JSON",
            ),
            (
                CopyJsonTarget::SupergroupFull(4),
                "supergroupFullInfo",
                "supergroupFullInfo JSON",
            ),
            (
                CopyJsonTarget::BasicGroup(5),
                "basicGroup",
                "basicGroup JSON",
            ),
            (
                CopyJsonTarget::BasicGroupFull(5),
                "basicGroupFullInfo",
                "basicGroupFullInfo JSON",
            ),
            (
                CopyJsonTarget::Message {
                    chat_id: 6,
                    message_id: 7,
                },
                "message",
                "message JSON",
            ),
        ];
        for (target, id, caption) in targets {
            assert_eq!(target.id(), id);
            assert_eq!(CopyJsonTarget::caption_for_id(id), Some(caption));
        }
        assert_eq!(CopyJsonTarget::caption_for_id("nope"), None);
    }
}
