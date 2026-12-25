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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_commands_and_ephemeral_flag() {
        let full = json!({
            "bot_info": {
                "commands": [
                    {"command": "weather", "description": "查看天气", "is_ephemeral": false},
                    {"command": "/secret", "description": "隐藏消息", "is_ephemeral": true},
                    {"command": " ", "description": "忽略"}
                ]
            }
        });
        let mut store = BotCommandsStore::default();
        store.apply_user_full(42, &full);
        let commands = store.user_commands(42);
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].command, "weather");
        assert!(!commands[0].is_ephemeral);
        assert_eq!(commands[1].command, "secret");
        assert!(commands[1].is_ephemeral);
    }

    #[test]
    fn parses_group_bot_commands_and_keeps_previous_when_missing() {
        let mut store = BotCommandsStore::default();
        let full = json!({
            "bot_commands": [{
                "bot_user_id": 9,
                "commands": [{"command": "start", "description": "开始", "is_ephemeral": false}]
            }]
        });
        store.apply_supergroup_full(7, &full);
        let bots = store.supergroup_commands(7);
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].bot_user_id, 9);
        assert_eq!(bots[0].commands[0].command, "start");

        // 回包不带 bot_commands：不清掉缓存里已有的命令。
        store.apply_supergroup_full(7, &json!({}));
        assert_eq!(store.supergroup_commands(7).len(), 1);
    }
}
