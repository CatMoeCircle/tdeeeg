//! 会话列表右击菜单的业务动作。
//!
//! 归档/取消归档、置顶、通知静音、标记已读/未读、
//! 清空历史、删除/退出会话。真实模式只发 TDLib 请求，由 updateChat* 回写；
//! demo 模式同步改本地 store，保证菜单动作可直接验收。

use super::*;

use super::debug_json::CopyJsonTarget;
use crate::data::text::FolderSource;
use crate::store::models::ChatKind;
use crate::tdlib::api::td_api as td;
use crate::ui::pages::chat_list::ChatListMenuAction;

/// 超过 366 天即视为永久静音。
pub(crate) const MUTE_FOREVER: i32 = 632_053_052;

fn chat_list_json(source: FolderSource, archived: bool) -> td::ChatList {
    if archived {
        td::ChatList::chatListArchive
    } else {
        match source {
            FolderSource::Folder(id) => td::ChatList::chatListFolder { chat_folder_id: id },
            FolderSource::Main | FolderSource::Category(_) => td::ChatList::chatListMain,
        }
    }
}

/// 只改静音时长，保留用户已有的声音、预览、故事等通知设置。
pub(super) fn with_mute_for(mut settings: Value, mute_for: i32) -> Value {
    if let Some(object) = settings.as_object_mut() {
        object.remove("@extra");
        object.insert("use_default_mute_for".to_owned(), json!(false));
        object.insert("mute_for".to_owned(), json!(mute_for));
    }
    settings
}

impl App {
    /// 右击会话时刷新最新 chat 对象，保证菜单使用当前位置来源与删除能力。
    pub(crate) fn refresh_chat_for_menu(&mut self, chat_id: i64) {
        if self.mock {
            return;
        }
        let _ = self.queue.push(
            format!("chat_menu:refresh:{chat_id}"),
            Priority::High,
            td::get_chat(chat_id),
        );
    }

    pub(crate) fn set_chat_archived(&mut self, chat_id: i64, archived: bool) {
        if self.mock {
            self.demo_set_archived(chat_id, archived);
            return;
        }
        let list = if archived {
            td::ChatList::chatListArchive
        } else {
            td::ChatList::chatListMain
        };
        self.send(
            td::add_chat_to_list(chat_id, list).with_extra(&format!("chat_menu:archive:{chat_id}")),
        );
    }

    pub(crate) fn set_chat_pinned(
        &mut self,
        chat_id: i64,
        source: FolderSource,
        archived: bool,
        pinned: bool,
    ) {
        if self.mock {
            // 置顶按 list 独立：分组内的置顶只写该分组的位置。
            self.demo_update_chat(chat_id, |item| match source {
                FolderSource::Folder(folder_id) => item.set_folder_pinned(folder_id, pinned),
                FolderSource::Main | FolderSource::Category(_) => item.pinned = pinned,
            });
            return;
        }
        self.send(
            td::toggle_chat_is_pinned(chat_list_json(source, archived), chat_id, pinned)
                .with_extra(&format!("chat_menu:pin:{chat_id}")),
        );
    }

    pub(crate) fn set_chat_muted(&mut self, chat_id: i64, mute_for: i32) {
        if self.mock {
            self.demo_update_chat(chat_id, |item| item.muted = mute_for > 0);
            return;
        }
        // setChatNotificationSettings 要求完整对象；先取现值，避免静音时重置
        // 用户自定义的通知声音 / 预览 / 故事设置。
        self.send(
            td::get_chat(chat_id).with_extra(&format!("chat_menu:mute_fetch:{chat_id}:{mute_for}")),
        );
    }

    pub(crate) fn mark_chat_read_state(&mut self, item: &ChatItem, read: bool) {
        let chat_id = item.id;
        if self.mock {
            self.demo_update_chat(chat_id, |cached| {
                if read {
                    cached.unread = 0;
                    cached.marked_as_unread = false;
                } else {
                    cached.marked_as_unread = true;
                }
            });
            return;
        }

        if read {
            if item.unread > 0 && item.last_message_id > 0 {
                self.send(
                    td::view_messages(chat_id, vec![item.last_message_id], true)
                        .source(td::MessageSource::messageSourceChatList)
                        .with_extra(&format!("chat_menu:read:{chat_id}")),
                );
            }
            if item.marked_as_unread {
                self.send(
                    td::toggle_chat_is_marked_as_unread(chat_id, false)
                        .with_extra(&format!("chat_menu:unread:{chat_id}")),
                );
            }
        } else {
            self.send(
                td::toggle_chat_is_marked_as_unread(chat_id, true)
                    .with_extra(&format!("chat_menu:unread:{chat_id}")),
            );
        }
    }

    /// 清空聊天历史（不动会话本身 / 不退出群组）。
    ///
    /// 真实模式走 TDLib `deleteChatHistory(chat_id, false, false)`：
    /// `remove_from_chat_list = false` 保留会话行，`revoke = false` 只删本端。
    /// demo 构建同步清掉本地视图状态并给可见反馈（V3），不静默返回。
    pub(crate) fn clear_chat_history(&mut self, item: &ChatItem) {
        let chat_id = item.id;
        if self.mock {
            // demo 的 self.messages 只装当前打开会话的历史，整表清空即可。
            self.messages.clear();
            self.messages_loaded = true;
            self.demo_update_chat(chat_id, |cached| {
                cached.last_message.clear();
                cached.last_message_date = 0;
                cached.last_message_id = 0;
                cached.sender = None;
                cached.draft = None;
            });
            crate::ui::components::toast::success("已清空聊天历史");
            return;
        }
        if let Err(error) = self.send_result(
            td::delete_chat_history(chat_id, false, false)
                .with_extra(&format!("chat_menu:clear_history:{chat_id}")),
        ) {
            crate::ui::components::toast::error(format!("清空历史失败：{error}"));
            eprintln!("[tdlib] clear history {chat_id}: {error}");
        }
    }

    pub(crate) fn delete_chat_from_list(&mut self, item: &ChatItem) {
        let chat_id = item.id;
        if self.mock {
            self.demo_remove_chat(chat_id);
            return;
        }

        match item.kind {
            ChatKind::Channel => {
                // 频道 / 广播频道：leaveChat 之后就退出订阅并移出列表；
                // 再补 deleteChatHistory 会被 TDLib 拒绝（不是成员，删不了历史）。
                self.send(
                    td::leave_chat(chat_id).with_extra(&format!("chat_menu:leave:{chat_id}")),
                );
            }
            ChatKind::Group => {
                self.send(
                    td::leave_chat(chat_id).with_extra(&format!("chat_menu:leave:{chat_id}")),
                );
                self.send(
                    td::delete_chat_history(chat_id, true, false)
                        .with_extra(&format!("chat_menu:delete:{chat_id}")),
                );
            }
            ChatKind::Secret => {
                self.send(
                    td::delete_chat(chat_id).with_extra(&format!("chat_menu:delete:{chat_id}")),
                );
                if let Some(secret_chat_id) = item.secret_chat_id.filter(|id| *id > 0) {
                    self.send(
                        td::close_secret_chat(secret_chat_id)
                            .with_extra(&format!("chat_menu:secret-close:{chat_id}")),
                    );
                }
            }
            _ => {
                self.send(
                    td::delete_chat_history(chat_id, true, false)
                        .with_extra(&format!("chat_menu:delete:{chat_id}")),
                );
            }
        }
    }

    /// 会话列表右键菜单动作分发：UI 只产出纯数据，TDLib 请求集中在这里。
    pub(crate) fn dispatch_chat_list_menu_action(&mut self, action: ChatListMenuAction) {
        match action {
            ChatListMenuAction::Archive(chat_id) => self.set_chat_archived(chat_id, true),
            ChatListMenuAction::Unarchive(chat_id) => self.set_chat_archived(chat_id, false),
            ChatListMenuAction::Pin {
                chat_id,
                source,
                archived,
                pinned,
            } => self.set_chat_pinned(chat_id, source, archived, pinned),
            ChatListMenuAction::ToggleRead { chat, read } => self.mark_chat_read_state(&chat, read),
            ChatListMenuAction::ClearHistory(chat) => self.clear_chat_history(&chat),
            ChatListMenuAction::Mute { chat_id, mute } => {
                self.set_chat_muted(chat_id, if mute { MUTE_FOREVER } else { 0 })
            }
            ChatListMenuAction::ToggleFolder {
                chat_id,
                folder_id,
                add,
            } => self.set_chat_in_folder(chat_id, folder_id, add),
            ChatListMenuAction::OpenFolderSettings => {
                self.route = Route::Settings;
                self.settings_page = SettingsPage::Folders;
            }
            ChatListMenuAction::LeaveChat(chat) | ChatListMenuAction::DeleteChat(chat) => {
                self.delete_chat_from_list(&chat)
            }
            ChatListMenuAction::CopyJsonChat(chat_id) => {
                self.request_copy_json(CopyJsonTarget::Chat(chat_id))
            }
            ChatListMenuAction::CopyJsonUser(user_id) => {
                self.request_copy_json(CopyJsonTarget::User(user_id))
            }
            ChatListMenuAction::CopyJsonUserFull(user_id) => {
                self.request_copy_json(CopyJsonTarget::UserFull(user_id))
            }
            ChatListMenuAction::CopyJsonSecretChat(secret_chat_id) => {
                self.request_copy_json(CopyJsonTarget::SecretChat(secret_chat_id))
            }
            ChatListMenuAction::CopyJsonSupergroup(supergroup_id) => {
                self.request_copy_json(CopyJsonTarget::Supergroup(supergroup_id))
            }
            ChatListMenuAction::CopyJsonSupergroupFull(supergroup_id) => {
                self.request_copy_json(CopyJsonTarget::SupergroupFull(supergroup_id))
            }
            ChatListMenuAction::CopyJsonBasicGroup(basic_group_id) => {
                self.request_copy_json(CopyJsonTarget::BasicGroup(basic_group_id))
            }
            ChatListMenuAction::CopyJsonBasicGroupFull(basic_group_id) => {
                self.request_copy_json(CopyJsonTarget::BasicGroupFull(basic_group_id))
            }
        }
    }

    /// 加入 / 移出聊天文件夹。
    ///
    /// TDLib 没有 removeChatFromList：移出必须读回完整 chatFolder 再 editChatFolder
    /// （对照 utils/chat/ removeFolderChat）——显式包含的从
    /// pinned/included 摘掉，规则隐式包含的改写成「始终排除」，否则规则会把会话带回来。
    pub(crate) fn set_chat_in_folder(&mut self, chat_id: i64, folder_id: i32, add: bool) {
        if self.mock {
            self.demo_update_chat(chat_id, |item| {
                if add {
                    // 示例数据没有服务端 order：按最后消息时间排进分组。
                    let order = item.last_message_date.max(1);
                    item.set_folder_position(folder_id, order, false);
                } else {
                    item.set_folder_position(folder_id, 0, false);
                }
            });
            crate::ui::components::toast::success(if add {
                "已加入分组"
            } else {
                "已移出分组"
            });
            return;
        }

        if add {
            self.send(
                td::add_chat_to_list(
                    chat_id,
                    td::ChatList::chatListFolder {
                        chat_folder_id: folder_id,
                    },
                )
                .with_extra(&format!("chat_menu:folder_add:{chat_id}:{folder_id}")),
            );
            return;
        }

        let Some(detail) = self.server.folders.details.get(&folder_id).cloned() else {
            // 详情由 updateChatFolders 自动请求；还没到时补一次（回复由 settings 的
            // "folder:<id>" 分支写进 server.folders.details），本次先提示重试。
            self.send(td::get_chat_folder(folder_id).with_extra(&format!("folder:{folder_id}")));
            crate::ui::components::toast::info("分组信息加载中，请稍后重试");
            return;
        };
        let Some(folder) = remove_chat_from_folder_json(detail, chat_id) else {
            crate::ui::components::toast::warning("分组信息解析失败");
            return;
        };
        self.send(
            td::edit_chat_folder(folder_id, folder)
                .with_extra(&format!("chat_menu:folder_remove:{chat_id}:{folder_id}")),
        );
    }

    fn demo_update_chat(&mut self, chat_id: i64, update: impl Fn(&mut ChatItem)) {
        if let Some(mut item) = self.chats.get(chat_id).cloned() {
            update(&mut item);
            self.chats.insert(item);
        }
        if let Some(item) = self
            .archived_chats
            .iter_mut()
            .find(|candidate| candidate.id == chat_id)
        {
            update(item);
        }
    }

    fn demo_set_archived(&mut self, chat_id: i64, archived: bool) {
        let current = self.chats.get(chat_id).cloned().or_else(|| {
            self.archived_chats
                .iter()
                .find(|item| item.id == chat_id)
                .cloned()
        });
        let Some(mut item) = current else {
            return;
        };
        item.archived = archived;
        // 归档 = 离开 chatListMain；取消归档 = 回到主列表（demo 同步这条归属）。
        item.in_main = !archived;
        if archived {
            if item.order == 0 {
                item.order = unix_now();
            }
            self.chats.insert(item.clone());
            if !self
                .archived_chats
                .iter()
                .any(|candidate| candidate.id == chat_id)
            {
                self.archived_chats.push(item);
            }
        } else {
            self.chats.insert(item);
            self.archived_chats
                .retain(|candidate| candidate.id != chat_id);
        }
        self.archived_chats.sort_by(|a, b| b.order.cmp(&a.order));
        self.archive_count = self.archived_chats.len() as i32;
    }

    fn demo_remove_chat(&mut self, chat_id: i64) {
        self.chats.remove(chat_id);
        self.archived_chats.retain(|item| item.id != chat_id);
        self.archive_count = self.archived_chats.len() as i32;
        if self.selected_chat == Some(chat_id) {
            self.selected_chat = None;
            self.messages.clear();
            self.messages_loaded = false;
            self.history = HistoryPaging::default();
            self.pinned = PinnedState::default();
        }
    }
}

/// 读取 chatFolder JSON 里的 chat id 数组（兼容数字 / 字符串两种 TDLib 序列化）。
fn folder_chat_ids(detail: &Value, key: &str) -> Vec<i64> {
    detail
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|value| {
                    value
                        .as_i64()
                        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn set_folder_chat_ids(detail: &mut Value, key: &str, ids: &[i64]) {
    if let Some(object) = detail.as_object_mut() {
        object.insert(key.to_owned(), json!(ids));
    }
}

/// 把会话从某个 chatFolder 移出（对照 removeFolderChat）。
fn remove_chat_from_folder_json(mut detail: Value, chat_id: i64) -> Option<td::ChatFolder> {
    let mut pinned = folder_chat_ids(&detail, "pinned_chat_ids");
    let mut included = folder_chat_ids(&detail, "included_chat_ids");
    let mut excluded = folder_chat_ids(&detail, "excluded_chat_ids");
    let was_explicit = pinned.contains(&chat_id) || included.contains(&chat_id);
    pinned.retain(|id| *id != chat_id);
    included.retain(|id| *id != chat_id);
    excluded.retain(|id| *id != chat_id);
    if !was_explicit {
        excluded.push(chat_id);
    }
    set_folder_chat_ids(&mut detail, "pinned_chat_ids", &pinned);
    set_folder_chat_ids(&mut detail, "included_chat_ids", &included);
    set_folder_chat_ids(&mut detail, "excluded_chat_ids", &excluded);
    if detail.get("@type").and_then(Value::as_str) != Some("chatFolder") {
        // 正常不会走到：分组详情来自 getChatFolder 回复；保留「解析失败」提示语义。
        return None;
    }
    Some(super::settings_tdlib::folder_to_chat_folder(&detail))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat_list_value(source: FolderSource, archived: bool) -> Value {
        serde_json::to_value(chat_list_json(source, archived)).expect("chatList 序列化失败")
    }

    #[test]
    fn pin_uses_the_visible_folder_or_archive_list() {
        assert_eq!(
            chat_list_value(FolderSource::Main, false),
            json!({ "@type": "chatListMain" })
        );
        assert_eq!(
            chat_list_value(FolderSource::Folder(7), false),
            json!({ "@type": "chatListFolder", "chat_folder_id": 7 })
        );
        assert_eq!(
            chat_list_value(FolderSource::Folder(7), true),
            json!({ "@type": "chatListArchive" })
        );
    }

    #[test]
    fn mute_preserves_existing_notification_options() {
        let settings = with_mute_for(
            json!({
                "@type": "chatNotificationSettings",
                "@extra": "chat_menu:mute_fetch:42:3600",
                "use_default_mute_for": true,
                "mute_for": 0,
                "use_default_sound": false,
                "sound_id": 123,
                "use_default_show_preview": false,
                "show_preview": false,
                "use_default_mute_stories": false,
                "mute_stories": true
            }),
            3600,
        );
        assert_eq!(settings["mute_for"], 3600);
        assert_eq!(settings["use_default_mute_for"], false);
        assert_eq!(settings["use_default_sound"], false);
        assert_eq!(settings["sound_id"], 123);
        assert_eq!(settings["show_preview"], false);
        assert_eq!(settings["mute_stories"], true);
        assert!(settings.get("@extra").is_none());
    }

    fn folder_detail() -> Value {
        json!({
            "@type": "chatFolder",
            "name": {
                "@type": "chatFolderName",
                "text": { "@type": "formattedText", "text": "Work", "entities": [] },
                "animate_custom_emoji": false
            },
            "icon": null,
            "color_id": -1,
            "is_shareable": false,
            "pinned_chat_ids": [11],
            "included_chat_ids": [22, 33],
            "excluded_chat_ids": [44],
            "exclude_muted": false,
            "exclude_read": false,
            "exclude_archived": false,
            "include_contacts": false,
            "include_non_contacts": false,
            "include_bots": false,
            "include_groups": false,
            "include_channels": false
        })
    }

    fn folder_ids_of(folder: &td::ChatFolder) -> (Vec<i64>, Vec<i64>, Vec<i64>) {
        match folder {
            td::ChatFolder::chatFolder {
                pinned_chat_ids,
                included_chat_ids,
                excluded_chat_ids,
                ..
            } => (
                pinned_chat_ids.clone(),
                included_chat_ids.clone(),
                excluded_chat_ids.clone(),
            ),
        }
    }

    #[test]
    fn remove_explicit_chat_only_drops_membership() {
        // 显式包含（included）→ 只摘掉，不应该改写成排除。
        let folder = remove_chat_from_folder_json(folder_detail(), 22).expect("解析 chatFolder");
        let (pinned, included, excluded) = folder_ids_of(&folder);
        assert_eq!(pinned, vec![11]);
        assert_eq!(included, vec![33]);
        assert_eq!(excluded, vec![44]);
    }

    #[test]
    fn remove_implicit_chat_rewrites_as_excluded() {
        // 规则隐式包含（不在 pinned/included 里）→ 追加到 excluded，否则规则会带回来。
        let folder = remove_chat_from_folder_json(folder_detail(), 77).expect("解析 chatFolder");
        let (pinned, included, excluded) = folder_ids_of(&folder);
        assert_eq!(pinned, vec![11]);
        assert_eq!(included, vec![22, 33]);
        assert_eq!(excluded, vec![44, 77]);
    }

    #[test]
    fn remove_pinned_chat_keeps_other_arrays() {
        let folder = remove_chat_from_folder_json(folder_detail(), 11).expect("解析 chatFolder");
        let (pinned, _, excluded) = folder_ids_of(&folder);
        assert!(pinned.is_empty());
        assert_eq!(excluded, vec![44]);
    }
}
