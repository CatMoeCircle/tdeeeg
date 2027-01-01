//! Bot 命令缓存：消息输入框输入 `/` 时的命令候选数据源。
//!
//! TDLib 的 bot 命令分散在三处 full info：
//! - 私聊 bot：`userFullInfo.bot_info.commands`（key = bot user id）
//! - 普通群：`basicGroupFullInfo.bot_commands`（key = basic group id）
//! - 超级群 / 频道：`supergroupFullInfo.bot_commands`（key = supergroup id）
//!
//! 本模块只做纯数据和 JSON 解析；请求与 UI 交互由 App / UI 层负责。

use std::collections::HashMap;

use serde_json::Value;

use crate::store::models::{ChatItem, ChatKind, UserInfo};

/// 一条 bot 命令（`/command` + 说明，以及是否隐藏消息命令）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BotCommandItem {
    /// 不带前导 `/` 的命令名。
    pub command: String,
    pub description: String,
    /// `botCommand.is_ephemeral`：执行后发送「仅自己可见」的隐藏消息（UI 显示眼睛划掉图标）。
    pub is_ephemeral: bool,
}

/// 某个 bot 在一个群（或超级群）里的命令表。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatBotCommands {
    pub bot_user_id: i64,
    pub commands: Vec<BotCommandItem>,
}

/// 当前账户已知的 bot 命令缓存。
#[derive(Debug, Default)]
pub struct BotCommandsStore {
    users: HashMap<i64, Vec<BotCommandItem>>,
    basic_groups: HashMap<i64, Vec<ChatBotCommands>>,
    supergroups: HashMap<i64, Vec<ChatBotCommands>>,
}

impl BotCommandsStore {
    pub fn user_commands(&self, user_id: i64) -> &[BotCommandItem] {
        self.users.get(&user_id).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn basic_group_commands(&self, group_id: i64) -> &[ChatBotCommands] {
        self.basic_groups
            .get(&group_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn supergroup_commands(&self, supergroup_id: i64) -> &[ChatBotCommands] {
        self.supergroups
            .get(&supergroup_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// `userFullInfo`（getUserFullInfo 回包 / updateUserFullInfo）里的 bot 命令。
    ///
    /// 只在回包确实带 `bot_info` 时覆盖：普通用户 / 部分封装没有这个对象，不能清掉已知命令。
    pub fn apply_user_full(&mut self, user_id: i64, full: &Value) {
        let Some(commands) = full.pointer("/bot_info/commands") else {
            return;
        };
        let parsed = parse_command_list(commands);
        if parsed.is_empty() {
            self.users.remove(&user_id);
        } else {
            self.users.insert(user_id, parsed);
        }
    }

    /// `basicGroupFullInfo.bot_commands`（getBasicGroupFullInfo 回包 / updateBasicGroupFullInfo）。
    pub fn apply_basic_group_full(&mut self, group_id: i64, full: &Value) {
        let Some(list) = full.get("bot_commands") else {
            return;
        };
        let parsed = parse_chat_bot_commands(list);
        if parsed.is_empty() {
            self.basic_groups.remove(&group_id);
        } else {
            self.basic_groups.insert(group_id, parsed);
        }
    }

    /// `supergroupFullInfo.bot_commands`（getSupergroupFullInfo 回包 / updateSupergroupFullInfo）。
    pub fn apply_supergroup_full(&mut self, supergroup_id: i64, full: &Value) {
        let Some(list) = full.get("bot_commands") else {
            return;
        };
        let parsed = parse_chat_bot_commands(list);
        if parsed.is_empty() {
            self.supergroups.remove(&supergroup_id);
        } else {
            self.supergroups.insert(supergroup_id, parsed);
        }
    }

    /// 当前会话里能接收这条 ephemeral 命令的机器人。
    ///
    /// 规则对齐官方安卓 `EphemeralMessagesHelper.getEphemeralCommandBotId`：
    /// - `/cmd`：只有唯一一个机器人定义了该命令且标记 `is_ephemeral` 才返回它；多个机器人同名时不猜。
    /// - `/cmd@bot`：只在公开用户名完全匹配的那个机器人里查命令。
    pub fn ephemeral_command_bot(
        &self,
        chat: &ChatItem,
        users: &HashMap<i64, UserInfo>,
        text: &str,
    ) -> Option<i64> {
        let (command, mention) = parse_command_token(text)?;
        let mut candidates: Vec<(i64, &BotCommandItem)> = Vec::new();
        if chat.kind == ChatKind::Bot {
            if let Some(user_id) = chat.user_id {
                for item in self.user_commands(user_id) {
                    candidates.push((user_id, item));
                }
            }
        }
        if let Some(group_id) = chat.basic_group_id {
            for bot in self.basic_group_commands(group_id) {
                for item in &bot.commands {
                    candidates.push((bot.bot_user_id, item));
                }
            }
        }
        if let Some(supergroup_id) = chat.supergroup_id {
            for bot in self.supergroup_commands(supergroup_id) {
                for item in &bot.commands {
                    candidates.push((bot.bot_user_id, item));
                }
            }
        }
        if let Some(mention) = mention {
            for (bot_id, item) in candidates {
                let username = users
                    .get(&bot_id)
                    .and_then(|user| user.username.as_deref())
                    .map(str::trim)
                    .map(|username| username.trim_start_matches('@'))
                    .unwrap_or_default();
                if !username.eq_ignore_ascii_case(mention) {
                    continue;
                }
                if item.command.eq_ignore_ascii_case(command) && item.is_ephemeral {
                    return Some(bot_id);
                }
            }
            return None;
        }
        let mut found_bot: Option<i64> = None;
        let mut found_ephemeral = false;
        for (bot_id, item) in candidates {
            if !item.command.eq_ignore_ascii_case(command) {
                continue;
            }
            if found_bot.is_some_and(|existing| existing != bot_id) {
                return None;
            }
            found_bot = Some(bot_id);
            found_ephemeral = item.is_ephemeral;
        }
        found_ephemeral.then_some(found_bot).flatten()
    }

    /// 示例构建（只有 `--features demo`）播种用：不经过 TDLib full info。
    #[cfg(feature = "demo")]
    pub fn set_user_commands(&mut self, user_id: i64, commands: Vec<BotCommandItem>) {
        if commands.is_empty() {
            self.users.remove(&user_id);
        } else {
            self.users.insert(user_id, commands);
        }
    }
}

fn parse_command_list(value: &Value) -> Vec<BotCommandItem> {
    value
        .as_array()
        .map(|items| items.iter().filter_map(parse_command).collect())
        .unwrap_or_default()
}

fn parse_chat_bot_commands(value: &Value) -> Vec<ChatBotCommands> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|entry| {
                    let bot_user_id = entry.get("bot_user_id")?.as_i64()?;
                    let commands = parse_command_list(entry.get("commands")?);
                    (!commands.is_empty()).then_some(ChatBotCommands {
                        bot_user_id,
                        commands,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_command(value: &Value) -> Option<BotCommandItem> {
    let command = value
        .get("command")?
        .as_str()?
        .trim()
        .trim_start_matches('/');
    if command.is_empty() {
        return None;
    }
    Some(BotCommandItem {
        command: command.to_owned(),
        description: value
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned(),
        is_ephemeral: value
            .get("is_ephemeral")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// 从消息正文解析 `/command` 或 `/command@bot` 前缀。
pub fn parse_command_token(text: &str) -> Option<(&str, Option<&str>)> {
    let body = text.trim_start().strip_prefix('/')?;
    let token = body.split_whitespace().next()?;
    let (command, mention) = match token.split_once('@') {
        Some((command, mention)) => {
            let mention = mention.trim_start_matches('@');
            if mention.is_empty() {
                return None;
            }
            (command, Some(mention))
        }
        None => (token, None),
    };
    let command = command.trim();
    (!command.is_empty()).then_some((command, mention))
}

#[cfg(test)]
mod ephemeral_command_tests {
    use super::*;

    fn command(name: &str, is_ephemeral: bool) -> BotCommandItem {
        BotCommandItem {
            command: name.to_owned(),
            description: String::new(),
            is_ephemeral,
        }
    }

    fn bot_chat(id: i64) -> ChatItem {
        ChatItem {
            kind: ChatKind::Bot,
            user_id: Some(id),
            ..Default::default()
        }
    }

    #[test]
    fn matches_ephemeral_private_bot_command_and_mention() {
        let mut store = BotCommandsStore::default();
        store
            .users
            .insert(7, vec![command("secret", true), command("plain", false)]);
        let users = HashMap::from([(
            7,
            UserInfo {
                username: Some("MyBot".to_owned()),
                ..Default::default()
            },
        )]);
        let chat = bot_chat(7);
        assert_eq!(
            store.ephemeral_command_bot(&chat, &users, "/secret"),
            Some(7)
        );
        assert_eq!(
            store.ephemeral_command_bot(&chat, &users, "  /secret"),
            Some(7)
        );
        assert_eq!(
            store.ephemeral_command_bot(&chat, &users, "/SECRET@mybot arg"),
            Some(7)
        );
        assert_eq!(store.ephemeral_command_bot(&chat, &users, "/plain"), None);
        assert_eq!(
            store.ephemeral_command_bot(&chat, &users, "/secret@other"),
            None
        );
        assert_eq!(store.ephemeral_command_bot(&chat, &users, "secret"), None);
    }

    #[test]
    fn ambiguous_group_command_is_not_guessed_but_explicit_mention_works() {
        let mut store = BotCommandsStore::default();
        store.basic_groups.insert(
            1,
            vec![
                ChatBotCommands {
                    bot_user_id: 7,
                    commands: vec![command("secret", true)],
                },
                ChatBotCommands {
                    bot_user_id: 8,
                    commands: vec![command("secret", true)],
                },
            ],
        );
        let users = HashMap::from([
            (
                7,
                UserInfo {
                    username: Some("BotA".to_owned()),
                    ..Default::default()
                },
            ),
            (
                8,
                UserInfo {
                    username: Some("BotB".to_owned()),
                    ..Default::default()
                },
            ),
        ]);
        let chat = ChatItem {
            basic_group_id: Some(1),
            ..Default::default()
        };
        assert_eq!(store.ephemeral_command_bot(&chat, &users, "/secret"), None);
        assert_eq!(
            store.ephemeral_command_bot(&chat, &users, "/secret@BotB"),
            Some(8)
        );
        assert_eq!(
            store.ephemeral_command_bot(&chat, &users, "/secret@missing"),
            None
        );
    }
}
