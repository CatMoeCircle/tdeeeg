//! 服务消息文案：消息气泡与会话列表预览共用。
//!
//! 模板 key 与语言包一致；参数取自 TDLib content。列表预览必须和
//! 气泡使用同一套文案，不能再把未识别的 `messageXxx` 原样拼进预览。

use serde_json::Value;

use crate::data::text as message_text;
use crate::i18n;

/// 会话类型：服务消息分支（尤其 `messageChatAddMembers` 的自我加入）按它选 key。
///
/// 对频道 / 超级群 / 普通群
/// 使用三套不同的语言 key；列表预览必须和气泡走同一套判断。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServiceChat {
    /// 会话是频道（`ChatKind::Channel`）。
    pub is_channel: bool,
    /// 会话是超级群（`ChatItem.supergroup_id` 有值且不是频道）。
    pub is_supergroup: bool,
    /// 会话是秘密聊天（`ChatKind::Secret`）：自毁计时器走 `MessageLifetime*`。
    pub is_secret: bool,
    /// 这条消息的发送者 user id（`message.sender_id.user_id`；0 = 频道身份 / 未知）。
    pub sender_user_id: i64,
    /// 当前账号 user id（TDLib `Options.MyId`；0 = 未知）。
    pub self_user_id: i64,
}

/// 按 kind + data 生成可读文案；取不到参数时回落「服务消息」。
///
/// - `outgoing`：自己发的操作按语言包翻成「你」；
/// - `sender`：动作发起者的显示名（已由 App / ChatStore 补全）；
/// - `fallback_text`：mock 数据或旧调用方已有的现成文案。
pub fn service_text(
    kind: &str,
    data: &Value,
    outgoing: bool,
    sender: &str,
    fallback_text: &str,
    member_names: &[String],
    chat: ServiceChat,
) -> String {
    // 示例数据只有现成文案、没有 TDLib 原始参数（data 为空）：直接用那条文案。
    if data.is_null() && !fallback_text.trim().is_empty() {
        return fallback_text.to_owned();
    }
    // 只按 kind 走 JSON 取参数：入站不做 typed 反序列化。
    service_text_json(
        kind,
        data,
        outgoing,
        sender,
        fallback_text,
        member_names,
        chat,
    )
}

/// 自我加入判断：`messageChatAddMembers` 只加了一个成员，而且被加的成员就是发送者。
///
/// `single != 0 && message.SenderId is MessageSenderUser su && single == su.UserId`。
/// 列表快照只保留 `last_sender_id`；频道身份发送时它是 0，因此不会被误判。
fn is_self_join(kind: &str, data: &Value, chat: ServiceChat) -> bool {
    if kind != "messageChatAddMembers" || chat.sender_user_id == 0 {
        return false;
    }
    let ids = member_ids(data);
    ids.len() == 1 && ids[0] == chat.sender_user_id
}

/// `messageChatAddMembers.member_user_ids`（兼容数字 / 字符串两种序列化）。
fn member_ids(data: &Value) -> Vec<i64> {
    data.get("member_user_ids")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(int_of).collect())
        .unwrap_or_default()
}

/// `ReplaceWithLinks` 的列表形态：所有成员名用 `", "` 连接。
fn single_user_names(member_names: &[String]) -> Option<String> {
    let names: Vec<&str> = member_names
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// JSON 兼容路径（typed API 未覆盖的变体）：按 kind 字符串 + data 取参数。
fn service_text_json(
    kind: &str,
    data: &Value,
    outgoing: bool,
    sender: &str,
    fallback_text: &str,
    member_names: &[String],
    chat: ServiceChat,
) -> String {
    // 自我加入的消息即使 `is_outgoing` 也不显示「你 ...」：语言包 key
    // （ChannelMegaJoined / ActionAddUserSelfYou / ChannelJoined）本身已经是
    // 第一人称整句，带 un1 的模板要替换成「您」而不是「你」。
    let self_join = is_self_join(kind, data, chat);
    let actor = if outgoing && !self_join {
        i18n::tr("You", "你")
    } else if self_join {
        i18n::tr("ChatYourSelfName", "您")
    } else if sender.trim().is_empty() {
        i18n::tr_own("某位成员")
    } else {
        sender.to_owned()
    };
    // 目标用户：优先用解析好的真实名字（与消息气泡同源），取不到才退回「某位成员」。
    let member = member_names
        .iter()
        .find(|name| !name.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| i18n::tr_own("某位成员"));

    let text = match kind {
        // ── 群组/频道创建 ──
        "messageBasicGroupChatCreate" => {
            fill_names(&i18n::tr("ActionCreateGroup", "{0} 创建了群组"), &actor, "")
        }
        "messageSupergroupChatCreate" => i18n::tr("ActionCreateMega", "群组已创建"),
        // ── 标题 / 头像 ──
        "messageChatChangeTitle" => fill_names(
            &i18n::tr("ActionChangedTitle", "{0} 把群组名称改为「{1}」"),
            &actor,
            &str_at(data, "title"),
        ),
        "messageChatChangePhoto" => fill_names(
            &i18n::tr("ActionChangedPhoto", "{0} 修改了群组头像"),
            &actor,
            "",
        ),
        "messageChatDeletePhoto" => fill_names(
            &i18n::tr("ActionRemovedPhoto", "{0} 移除了群组头像"),
            &actor,
            "",
        ),
        // ── 成员变动 ──
        "messageChatAddMembers" => {
            let ids: Vec<i64> = member_ids(data);
            let single = if ids.len() == 1 { ids[0] } else { 0 };
            // 自我加入（messageChatAddMembers 把一个成员加进来，而成员就是发送者本人）：
            // 先按会话类型，再按是否自己。
            if self_join {
                let key = if chat.is_channel {
                    "EventLogChannelJoined"
                } else if chat.is_supergroup {
                    if chat.self_user_id != 0 && single == chat.self_user_id {
                        "ChannelMegaJoined"
                    } else {
                        "ActionAddUserSelfMega"
                    }
                } else if outgoing {
                    "ActionAddUserSelfYou"
                } else {
                    "ActionAddUserSelf"
                };
                // 语言包 key 一定要存在：缺了就显示 key 名，方便定位语言包问题
                // （列表预览没有服务消息那样的错误行，不能退回「你 添加了 某位成员」）。
                let template = i18n::tr(key, key);
                return finish_service_text(fill_names(&template, &actor, ""), fallback_text);
            }
            let count = ids.len();
            if count <= 1 {
                fill_names(
                    &i18n::tr("ActionAddUser", "{0} 把 {1} 加入群组"),
                    &actor,
                    &member,
                )
            } else {
                let joined =
                    single_user_names(member_names).unwrap_or_else(|| i18n::tr_own("某位成员"));
                fill_names(
                    &i18n::tr("ActionAddUser", "{0} 把 {1} 加入群组"),
                    &actor,
                    &joined,
                )
            }
        }
        "messageChatDeleteMember" => fill_names(
            &i18n::tr("ActionKickUser", "{0} 把 {1} 移出群组"),
            &actor,
            &member,
        ),
        "messageChatJoinByLink" | "messageChatJoinByRequest" => fill_names(
            &i18n::tr("ActionInviteUser", "{0} 通过邀请链接加入群组"),
            &actor,
            "",
        ),
        // ── 升级 / 置顶 / 截屏 ──
        "messageChatUpgradeTo" | "messageChatUpgradeFrom" => {
            i18n::tr("ActionMigrateFromGroup", "群组已升级为超级群组")
        }
        "messagePinMessage" => fill_names(
            &i18n::tr("ActionPinnedNoText", "{0} 置顶了一条消息"),
            &actor,
            "",
        ),
        "messageScreenshotTaken" => {
            fill_names(&i18n::tr("ActionTakeScreenshoot", "{0} 截屏了"), &actor, "")
        }
        // ── 主题 / 自动删除 / 内容保护 / 助力 ──
        "messageChatSetTheme" => {
            let theme_name = str_at(data, "theme_name");
            if theme_name.is_empty() {
                fill_names(
                    &i18n::tr("ChatThemeDisabled", "{0} 取消了聊天主题"),
                    &actor,
                    "",
                )
            } else {
                fill_names(
                    &i18n::tr("ChatThemeChangedTo", "{0} 把聊天主题改为 {1}"),
                    &actor,
                    &theme_name,
                )
            }
        }
        "messageChatSetMessageAutoDeleteTime" => {
            let secs = int_at(data, "message_auto_delete_time");
            let from_user = int_at(data, "from_user_id");
            if chat.is_secret {
                if secs > 0 {
                    let period = auto_delete_text(secs);
                    if outgoing {
                        i18n::tr(
                            "MessageLifetimeChangedOutgoing",
                            "您已将阅后即焚计时器设定为 {0}",
                        )
                        .replace("{0}", &period)
                    } else {
                        fill_names(
                            &i18n::tr("MessageLifetimeChanged", "{0} 已将阅后即焚计时器设定为 {1}"),
                            &actor,
                            &period,
                        )
                    }
                } else if outgoing {
                    i18n::tr("MessageLifetimeYouRemoved", "您已停用阅后即焚计时器")
                } else {
                    fill_names(
                        &i18n::tr("MessageLifetimeRemoved", "{0} 已停用阅后即焚计时器"),
                        &actor,
                        "",
                    )
                }
            } else if chat.is_channel {
                if secs > 0 {
                    let period = auto_delete_text(secs);
                    fill_args(
                        &i18n::tr(
                            "ActionTTLChannelChanged",
                            "此频道中的消息将在 {0} 后自动删除",
                        ),
                        &[&period],
                    )
                } else {
                    i18n::tr("ActionTTLChannelDisabled", "此频道中的消息将不会被自动删除")
                }
            } else if secs > 0 {
                let period = auto_delete_text(secs);
                // 全局默认计时器：from_user_id == 自己 → FromYou；别人 → 用其名字
                // （列表快照里已由 service_member_names 解好）。对齐气泡路径的
                // `AutoDeleteGlobalAction*` 分支。
                if from_user != 0 && from_user == chat.self_user_id {
                    fill_mixed(
                        &i18n::tr(
                            "AutoDeleteGlobalActionFromYou",
                            "您已为所有聊天已设置自毁计时器。\n此聊天中的所有新消息在发送 {0} 之后将自动删除。",
                        ),
                        &actor,
                        &[&period],
                    )
                } else if from_user != 0 {
                    let from_name = member_names
                        .iter()
                        .map(|name| name.trim())
                        .find(|name| !name.is_empty())
                        .unwrap_or("");
                    if !from_name.is_empty() {
                        fill_mixed(
                            &i18n::tr(
                                "AutoDeleteGlobalAction",
                                "un1 为所有聊天启用了自毁计时器。\n该聊天中的所有新消息将会在发送 {0} 后自动删除。",
                            ),
                            from_name,
                            &[&period],
                        )
                    } else if outgoing {
                        fill_args(
                            &i18n::tr("ActionTTLYouChanged", "您已设置消息在 {0} 后自动删除"),
                            &[&period],
                        )
                    } else {
                        fill_mixed(
                            &i18n::tr("ActionTTLChanged", "un1 已设置在 {0} 之后自动删除消息"),
                            &actor,
                            &[&period],
                        )
                    }
                } else if outgoing {
                    fill_args(
                        &i18n::tr("ActionTTLYouChanged", "您已设置消息在 {0} 后自动删除"),
                        &[&period],
                    )
                } else {
                    fill_mixed(
                        &i18n::tr("ActionTTLChanged", "un1 已设置在 {0} 之后自动删除消息"),
                        &actor,
                        &[&period],
                    )
                }
            } else if outgoing {
                i18n::tr("ActionTTLYouDisabled", "您关闭了自动删除定时器")
            } else {
                fill_names(
                    &i18n::tr("ActionTTLDisabled", "{0} 已停用自动删除计时器"),
                    &actor,
                    "",
                )
            }
        }
        // ── 礼物 ──────────────────────────────────────────────────────
        "messageGift" => {
            let stars = data
                .pointer("/gift/star_count")
                .and_then(int_of)
                .unwrap_or(0)
                + int_at(data, "prepaid_upgrade_star_count");
            let stars_text = plural_text("StarsCount", stars);
            let (key, own) = if outgoing {
                ("ActionGiftOutbound", "您已花费 **un2** 赠予礼物")
            } else {
                ("ActionGiftInbound", "un1 已花费 **un2** 赠予您一份礼物")
            };
            fill_names(&i18n::tr(key, own), &actor, &stars_text)
        }
        "messageChatHasProtectedContentToggled" => {
            let own = if bool_at(data, "has_protected_content") {
                "{0} 开启了内容保护"
            } else {
                "{0} 关闭了内容保护"
            };
            // 只有 SavingContentTitle（内容保护，名词），没有「开启/关闭内容保护」
            // 这句动作文案：走 tr_text，模板串交给自有文案表（切英文不留中文）。
            fill_names(&i18n::tr_text(own), &actor, "")
        }
        // ── 清单（新增任务 / 勾选任务）──
        //
        // 列表预览拿不到被
        // 引用的清单消息（`checklist_message_id` 指向的兄弟消息不在快照里），所以永远
        // 走「清单未知」分支：多任务用数量变体、单任务用任务文本变体。
        "messageChecklistTasksAdded" => {
            let tasks = checklist_added_tasks(data);
            match tasks.len() {
                // 官方 `Tasks.Count == 0` 返回空文案；预览没有可显示内容，交给外层兜底。
                0 => String::new(),
                1 => {
                    let key = if outgoing {
                        "TodoAddedTaskOutUnknown"
                    } else {
                        "TodoAddedTaskUnknown"
                    };
                    let own = if outgoing {
                        "你向清单中添加了新任务「{0}」"
                    } else {
                        "un1 向清单中添加了新任务「{0}」"
                    };
                    // 语言包 key 在 zh-hans 里只有一条（另一种口径缺失）：先按 key 取，
                    // 落空时用 tr_text 走自有文案表，避免切英文露出中文模板。
                    fill_mixed(&localized_template(key, own), &actor, &[&tasks[0]])
                }
                count => {
                    let key = if outgoing {
                        "TodoAddedTasksOutUnknown"
                    } else {
                        "TodoAddedTasksUnknown"
                    };
                    let own = if outgoing {
                        "你向清单中添加了 {0} 个任务"
                    } else {
                        "un1 向清单中添加了 {0} 个任务"
                    };
                    // 官方 `Locale.Declension(key, count)`：`{0}` = 数量。
                    fill_mixed(&localized_template(key, own), &actor, &[&count.to_string()])
                }
            }
        }
        "messageChecklistTasksDone" => {
            let added = int_list(data, "marked_as_done_task_ids");
            // 先看「标记完成」的一组，为空才用「标记未完成」的一组。
            let marked_as_done = !added.is_empty();
            let count = if marked_as_done {
                added.len()
            } else {
                int_list(data, "marked_as_not_done_task_ids").len()
            };
            if count == 0 {
                String::new()
            } else {
                // 预览拿不到任务文本（需要被引用的清单消息），统一用数量变体。
                let key = match (marked_as_done, outgoing) {
                    (true, false) => "TodoTasksCompleted",
                    (true, true) => "TodoTasksCompletedOut",
                    (false, false) => "TodoTasksNotCompleted",
                    (false, true) => "TodoTasksNotCompletedOut",
                };
                let own = match (marked_as_done, outgoing) {
                    (true, false) => "un1 将 {0} 个任务标记为完成",
                    (true, true) => "你将 {0} 个任务标记为完成",
                    (false, false) => "un1 将 {0} 个任务标记为未完成",
                    (false, true) => "你将 {0} 个任务标记为未完成",
                };
                fill_mixed(&localized_template(key, own), &actor, &[&count.to_string()])
            }
        }
        "messageChatBoost" => {
            let count = int_at(data, "boost_count").max(1);
            // 「{1} 已助推群组 {0} 次」（BoostingBoostsGroupByUserServiceMsgCount）：
            // 中文条用 `{0}` = 次数、`{1}` = 名字，英文条还带 `un1` 口径，两种都要填。
            let template = i18n::tr(
                "BoostingBoostsGroupByUserServiceMsgCount",
                "{1} 已助推群组 {0} 次",
            )
            .replace("**", "");
            template
                .replace("un1", &actor)
                .replacen("{0}", &count.to_string(), 1)
                .replacen("{1}", &actor, 1)
        }
        // ── 话题 ──
        "messageForumTopicCreated" => fill_names(
            &i18n::tr("EventLogCreateTopic", "{0} 创建了话题 {1}"),
            &actor,
            &str_at(data, "name"),
        ),
        "messageForumTopicEdited" => fill_names(
            &i18n::tr("TopicWasRenamedToAction", "{0} 把话题改名为 {1}"),
            &actor,
            &str_at(data, "name"),
        ),
        // ── 视频通话 ──
        "messageVideoChatStarted" => fill_names(
            &i18n::tr("ActionGroupCallStarted", "{0} 开始了视频通话"),
            &actor,
            "",
        ),
        "messageVideoChatEnded" => {
            let duration = message_text::duration_text(int_at(data, "duration") as i32);
            fill_args(
                &i18n::tr("ActionGroupCallEnded", "视频通话已结束（{0}）"),
                &[&duration],
            )
        }
        "messageVideoChatScheduled" => {
            let when = date_text(int_at(data, "start_date"));
            fill_args(
                &i18n::tr("ActionGroupCallScheduled", "视频通话已安排在 {0}"),
                &[&when],
            )
        }
        // ── 注册 / 自定义 / 游戏 ──
        "messageContactRegistered" => fill_names(
            &i18n::tr("ActionContactRegistered", "{0} 加入了 Telegram"),
            &actor,
            "",
        ),
        "messageCustomServiceAction" => {
            let custom = str_at(data, "text");
            if custom.is_empty() {
                String::new()
            } else {
                custom
            }
        }
        "messageGameScore" => {
            let score = int_at(data, "score");
            crate::i18n::tr_text("{actor} 在游戏中获得 {score} 分")
                .replace("{actor}", &actor)
                .replace("{score}", &score.to_string())
        }
        // ── 机器人 / Web App 授权 ──
        "messageBotWriteAccessAllowed" => {
            let domain = data
                .pointer("/reason/domain_name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            if domain.is_empty() {
                i18n::tr(
                    "ActionBotAllowedWebapp",
                    "你允许此机器人在其 Web App 中给你发消息",
                )
            } else {
                fill_args(
                    &i18n::tr(
                        "ActionBotAllowed",
                        "你允许此机器人在你登录 {0} 时给你发消息",
                    ),
                    &[domain],
                )
            }
        }
        // ── 兜底 ──
        _ => String::new(),
    };

    finish_service_text(text, fallback_text)
}

/// 终点兜底：有文案用文案，没有用调用方给的现成文案，最后统一「服务消息」。
fn finish_service_text(text: String, fallback_text: &str) -> String {
    if !text.trim().is_empty() {
        return text;
    }
    if !fallback_text.trim().is_empty() {
        return fallback_text.to_owned();
    }
    i18n::tr_own("服务消息")
}

/// 「发言者 + 目标」类模板：`un1`/`un2` 两套口径都兼容。
///
/// 英文包和多数中文条目用 `un1`/`un2`；另一部分中文条目用 `{0}`/`{1}` 表示同样的两个位置。
fn fill_names(template: &str, actor: &str, target: &str) -> String {
    let mut out = template.replace("**", "");
    if out.contains("un1") || out.contains("un2") {
        out = out.replace("un1", actor).replace("un2", target);
    } else {
        out = out.replace("{0}", actor).replace("{1}", target);
    }
    cleanup(out)
}

/// 「纯参数」类模板：`{0}`/`{1}` 按顺序替换成参数（没有发言者占位）。
fn fill_args(template: &str, args: &[&str]) -> String {
    let mut out = template.replace("**", "");
    for (ix, value) in args.iter().enumerate() {
        out = out.replace(&format!("{{{ix}}}"), value);
    }
    cleanup(out)
}

/// 语言包 key 优先，语言包缺这条时退回自有文案表的译文（而不是原样露出中文模板）。
///
/// 清单类服务消息在 zh-hans 只翻译了其中一种口径（Out / 非 Out 各缺一条），
/// 只走 `tr(key, own)` 会在中文界面露出英文、在英文界面露出中文。
fn localized_template(key: &str, own: &str) -> String {
    crate::i18n::lookup_exact(key).unwrap_or_else(|| i18n::tr_text(own))
}

/// 「发言者 + 参数」类模板：先填 `un1`，剩下的 `{n}` 按顺序填参数。
fn fill_mixed(template: &str, actor: &str, args: &[&str]) -> String {
    let mut out = template.replace("**", "");
    out = out.replace("un1", actor).replace("un2", "");
    // TDLib 直连的 pluralized 原始值用 `{n}` 表示数量（第一个参数）；缓存包用 `{0}`。
    if let Some(first) = args.first() {
        out = out.replace("{n}", first);
    }
    for (ix, value) in args.iter().enumerate() {
        out = out.replace(&format!("{{{ix}}}"), value);
    }
    cleanup(out)
}

/// 抹掉没被替换掉的占位符与多余空白，避免界面出现 `{1}` 这种裸标记。
fn cleanup(out: String) -> String {
    let mut out = out;
    for ix in 0..4 {
        out = out.replace(&format!("{{{ix}}}"), "");
    }
    out.trim().to_owned()
}

/// 复数资源（基键，不带 `_other`）：填 `{0}` / `{n}`，与气泡路径同一口径。
fn plural_text(key: &str, count: i64) -> String {
    let count_text = count.to_string();
    let text = i18n::tr_owned(key)
        .replace("{0}", &count_text)
        .replace("{n}", &count_text);
    if count == 1 && text.ends_with('s') && !text.ends_with("ss") {
        return text[..text.len() - 1].to_owned();
    }
    text
}

/// 自动删除时长文案（秒 → 语言包的 Seconds / Minutes / Hours / Days / Weeks /
/// Months / Years 基键；与 Unigram `Locale.FormatTtl` 一样，整周之外再补余数天）。
fn auto_delete_text(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        return plural_text("Seconds", secs);
    }
    if secs < 3_600 {
        return plural_text("Minutes", secs / 60);
    }
    if secs < 86_400 {
        return plural_text("Hours", secs / 3_600);
    }
    if secs < 604_800 {
        return plural_text("Days", secs / 86_400);
    }
    if secs < 2_678_400 {
        let weeks = secs / 604_800;
        let days = (secs % 604_800) / 86_400;
        let text = plural_text("Weeks", weeks);
        if days > 0 {
            return format!("{} {}", text, plural_text("Days", days));
        }
        return text;
    }
    if secs < 31_536_000 {
        return plural_text("Months", secs / 2_678_400);
    }
    plural_text("Years", secs / 31_536_000)
}

/// 时间戳 → 「今天 14:32」这样的日期 + 时间文案（视频通话预约用）。
fn date_text(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    format!(
        "{} {}",
        message_text::day_label(ts),
        message_text::clock_text(ts)
    )
}

fn int_at(data: &Value, key: &str) -> i64 {
    match data.get(key) {
        Some(Value::Number(number)) => number.as_i64().unwrap_or(0),
        Some(Value::String(text)) => text.parse().unwrap_or(0),
        _ => 0,
    }
}

/// `messageChecklistTasksAdded.tasks[i].text.text` → 任务纯文本（官方 `Tasks[i].Text`）。
///
/// 这两类 content 自带任务，预览不需要查被引用的清单消息。
fn checklist_added_tasks(data: &Value) -> Vec<String> {
    data.get("tasks")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.pointer("/text/text").and_then(Value::as_str))
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// 顶层数组里的 int32 id（`marked_as_done_task_ids` / `marked_as_not_done_task_ids`）。
fn int_list(data: &Value, key: &str) -> Vec<i64> {
    data.get(key)
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(int_of).collect())
        .unwrap_or_default()
}

/// 数组里的 int64 id：tdjson 会把超长整数序列化成字符串，两种都接受。
fn int_of(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn bool_at(data: &Value, key: &str) -> bool {
    data.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn str_at(data: &Value, key: &str) -> String {
    data.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bot_write_access_uses_connected_website_domain() {
        let data = json!({
            "@type": "messageBotWriteAccessAllowed",
            "reason": {
                "@type": "botWriteAccessAllowReasonConnectedWebsite",
                "domain_name": "example.com"
            }
        });
        let text = service_text(
            "messageBotWriteAccessAllowed",
            &data,
            true,
            "",
            "",
            &[],
            ServiceChat::default(),
        );
        assert!(text.contains("example.com"));
        assert!(!text.contains("messageBotWriteAccessAllowed"));
    }

    #[test]
    fn unknown_service_type_never_leaks_tdlib_type_name() {
        let data = json!({ "@type": "messageSomeFutureAction" });
        let text = service_text(
            "messageSomeFutureAction",
            &data,
            false,
            "",
            "",
            &[],
            ServiceChat::default(),
        );
        assert!(!text.contains("messageSomeFutureAction"));
    }

    #[test]
    fn json_content_builds_chat_change_title_text() {
        // JSON 路径按 kind 读 title 字段。
        let data = json!({ "@type": "messageChatChangeTitle", "title": "新标题" });
        let text = service_text(
            "messageChatChangeTitle",
            &data,
            false,
            "Alice",
            "",
            &[],
            ServiceChat::default(),
        );
        assert!(text.contains("新标题"), "typed 内核应读到 title：{text}");
        assert!(!text.contains("messageChatChangeTitle"));
    }

    #[test]
    fn kind_selects_template_not_payload_type() {
        // kind 与 data 的 @type 不一致：按 kind 生成文案
        // （messageChatChangePhoto 的文案不读 data，所以标题 X 不会出现）。
        let data = json!({ "@type": "messageChatChangeTitle", "title": "X" });
        let text = service_text(
            "messageChatChangePhoto",
            &data,
            false,
            "Alice",
            "",
            &[],
            ServiceChat::default(),
        );
        assert!(text.contains("Alice"), "应按 kind 生成发言者文案：{text}");
        assert!(
            !text.contains('X'),
            "不能按 data 的 @type 生成标题文案：{text}"
        );
        assert!(!text.contains("messageChatChangeTitle"));
    }

    #[test]
    fn chat_set_theme_falls_back_to_legacy_field_names() {
        let data = json!({
            "@type": "messageChatSetTheme",
            "theme": { "@type": "chatTheme", "name": "x" }
        });
        let text = service_text(
            "messageChatSetTheme",
            &data,
            false,
            "Alice",
            "",
            &[],
            ServiceChat::default(),
        );
        assert!(!text.contains("messageChatSetTheme"));
        assert!(!text.is_empty());
    }

    /// 会话列表预览的全局计时器文案与气泡同口径：`from_user_id == 自己` 用
    /// `AutoDeleteGlobalActionFromYou`，时长走 `Weeks` 基键（不是 `Weeks_other`）。
    #[test]
    fn ttl_global_preview_uses_global_key_and_week_base_key() {
        let data = json!({
            "@type": "messageChatSetMessageAutoDeleteTime",
            "message_auto_delete_time": 604_800,
            "from_user_id": 7
        });
        let chat = ServiceChat {
            self_user_id: 7,
            ..Default::default()
        };
        let text = service_text(
            "messageChatSetMessageAutoDeleteTime",
            &data,
            false,
            "海边的猫 @seacat",
            "",
            &[],
            chat,
        );
        let week = i18n::lookup_exact("Weeks").expect("Weeks");
        let week = week.replace("{0}", "1").replace("{n}", "1");
        let week = week.strip_suffix('s').unwrap_or(&week).to_owned();
        let expected = i18n::lookup_exact("AutoDeleteGlobalActionFromYou")
            .expect("AutoDeleteGlobalActionFromYou")
            .replace("{0}", &week);
        assert_eq!(text, expected);
    }

    /// 秘密聊天预览用 `MessageLifetimeChanged`，8 天 = 「1 周 1 天」（Unigram FormatTtl）。
    #[test]
    fn secret_ttl_preview_uses_lifetime_key_and_day_remainder() {
        let data = json!({
            "@type": "messageChatSetMessageAutoDeleteTime",
            "message_auto_delete_time": 8 * 86_400
        });
        let chat = ServiceChat {
            is_secret: true,
            ..Default::default()
        };
        let text = service_text(
            "messageChatSetMessageAutoDeleteTime",
            &data,
            false,
            "Alice",
            "",
            &[],
            chat,
        );
        let period = |key: &str, count: &str| {
            let raw = i18n::lookup_exact(key).expect(key);
            let unit = raw.replace("{0}", count).replace("{n}", count);
            unit.strip_suffix('s').unwrap_or(&unit).to_owned()
        };
        let expected = fill_names(
            &i18n::tr("MessageLifetimeChanged", "{0} 已将阅后即焚计时器设定为 {1}"),
            "Alice",
            &format!("{} {}", period("Weeks", "1"), period("Days", "1")),
        );
        assert_eq!(text, expected);
        assert!(!text.contains("ActionTTL"), "{text}");
    }

    /// 礼物消息的列表 / 回复预览也走 `ActionGiftInbound` + `StarsCount` 基键。
    #[test]
    fn gift_preview_uses_action_gift_inbound_and_stars_base_key() {
        let data = json!({
            "@type": "messageGift",
            "gift": { "star_count": 15 },
            "prepaid_upgrade_star_count": 0
        });
        let text = service_text(
            "messageGift",
            &data,
            false,
            "Alice",
            "",
            &[],
            ServiceChat::default(),
        );
        let stars = i18n::lookup_exact("StarsCount")
            .expect("StarsCount")
            .replace("{0}", "15")
            .replace("{n}", "15");
        let expected = fill_names(
            &i18n::tr("ActionGiftInbound", "un1 已花费 **un2** 赠予您一份礼物"),
            "Alice",
            &stars,
        );
        assert_eq!(text, expected);
        assert!(!text.contains("StarsCount_other"), "{text}");
        assert!(!text.contains("**"), "{text}");
    }

    /// 超级群里自己的 `messageChatAddMembers`：必须走 `ChannelMegaJoined`，
    /// 不能显示「你 添加了 某位成员」。
    #[test]
    fn supergroup_self_join_preview_uses_mega_key() {
        let data = json!({"@type": "messageChatAddMembers", "member_user_ids": [7]});
        let chat = ServiceChat {
            is_channel: false,
            is_supergroup: true,
            is_secret: false,
            sender_user_id: 7,
            self_user_id: 7,
        };
        let text = service_text("messageChatAddMembers", &data, true, "", "", &[], chat);
        assert_eq!(
            text,
            i18n::lookup_exact("ChannelMegaJoined").expect("应有 ChannelMegaJoined")
        );
        assert!(!text.contains("添加"), "{text}");
    }

    /// 超级群里别人加入：模板里的 un1 用发送者名，换行后的目标事实由 key 表达。
    #[test]
    fn supergroup_other_join_preview_uses_real_name() {
        let data = json!({"@type": "messageChatAddMembers", "member_user_ids": [8]});
        let chat = ServiceChat {
            is_channel: false,
            is_supergroup: true,
            is_secret: false,
            sender_user_id: 8,
            self_user_id: 7,
        };
        let text = service_text("messageChatAddMembers", &data, true, "", "", &[], chat);
        assert_eq!(
            text,
            fill_names(
                &i18n::lookup_exact("ActionAddUserSelfMega").expect("应有 ActionAddUserSelfMega"),
                &i18n::tr("ChatYourSelfName", "您"),
                ""
            )
        );
    }

    /// 普通群里别人把某成员加入：目标名字要用 users 表解析出的真实名字。
    #[test]
    fn basic_group_add_preview_uses_member_names() {
        let data = json!({"@type": "messageChatAddMembers", "member_user_ids": [8]});
        let names = vec!["阿泽".to_owned()];
        let chat = ServiceChat {
            sender_user_id: 9,
            self_user_id: 7,
            ..ServiceChat::default()
        };
        let text = service_text(
            "messageChatAddMembers",
            &data,
            false,
            "栗子",
            "",
            &names,
            chat,
        );
        assert!(text.contains("栗子") && text.contains("阿泽"), "{text}");
        assert!(!text.contains("某位成员"), "{text}");
    }

    // ── 清单（预览拿不到被引用清单，永远走「清单未知」/ 数量变体）──

    /// 新增多任务（入站）：`TodoAddedTasksUnknown`，`{0}` = 数量。
    #[test]
    fn checklist_added_preview_multi_tasks_uses_count() {
        let data = json!({
            "@type": "messageChecklistTasksAdded",
            "checklist_message_id": 42,
            "tasks": [
                { "id": 1, "text": { "text": "买牛奶", "entities": [] } },
                { "id": 2, "text": { "text": "买面包", "entities": [] } },
            ],
        });
        let text = service_text(
            "messageChecklistTasksAdded",
            &data,
            false,
            "栗子",
            "",
            &[],
            ServiceChat::default(),
        );
        let expect = fill_mixed(&i18n::tr("TodoAddedTasksUnknown", ""), "栗子", &["2"]);
        assert_eq!(text, expect);
        assert!(!text.contains("服务消息"), "{text}");
        assert!(!text.contains("messageChecklistTasksAdded"), "{text}");
        assert!(!text.contains("{0}") && !text.contains("**"), "{text}");
    }

    /// 新增单任务（入站）：`TodoAddedTaskUnknown`，`{0}` = 任务文本。
    #[test]
    fn checklist_added_preview_single_task_uses_task_text() {
        let data = json!({
            "@type": "messageChecklistTasksAdded",
            "tasks": [{ "id": 1, "text": { "text": "买牛奶", "entities": [] } }],
        });
        let text = service_text(
            "messageChecklistTasksAdded",
            &data,
            false,
            "栗子",
            "",
            &[],
            ServiceChat::default(),
        );
        let expect = fill_mixed(&i18n::tr("TodoAddedTaskUnknown", ""), "栗子", &["买牛奶"]);
        assert_eq!(text, expect);
        assert!(!text.contains("服务消息"), "{text}");
        assert!(!text.contains("{0}") && !text.contains("**"), "{text}");
    }

    /// 新增多任务（出站）：走 `…OutUnknown`，`un1` 由「你」替换。
    #[test]
    fn checklist_added_preview_outgoing_uses_out_key() {
        let data = json!({
            "@type": "messageChecklistTasksAdded",
            "tasks": [
                { "id": 1, "text": { "text": "买牛奶", "entities": [] } },
                { "id": 2, "text": { "text": "买面包", "entities": [] } },
            ],
        });
        let text = service_text(
            "messageChecklistTasksAdded",
            &data,
            true,
            "",
            "",
            &[],
            ServiceChat::default(),
        );
        let expect = fill_mixed(
            &i18n::tr("TodoAddedTasksOutUnknown", ""),
            &i18n::tr("You", "你"),
            &["2"],
        );
        assert_eq!(text, expect);
        assert!(!text.contains("{0}") && !text.contains("**"), "{text}");
    }

    /// 勾选多任务（入站）：`TodoTasksCompleted`，`{0}` = 数量。
    #[test]
    fn checklist_done_preview_multi_uses_completed_count() {
        let data = json!({
            "@type": "messageChecklistTasksDone",
            "marked_as_done_task_ids": [1, 2],
            "marked_as_not_done_task_ids": [],
        });
        let text = service_text(
            "messageChecklistTasksDone",
            &data,
            false,
            "栗子",
            "",
            &[],
            ServiceChat::default(),
        );
        let expect = fill_mixed(&i18n::tr("TodoTasksCompleted", ""), "栗子", &["2"]);
        assert_eq!(text, expect);
        assert!(!text.contains("服务消息"), "{text}");
        assert!(!text.contains("{0}") && !text.contains("**"), "{text}");
    }

    /// 勾选单任务（入站）：预览拿不到任务文本，仍用数量变体（数量 = 1）。
    #[test]
    fn checklist_done_preview_single_uses_count_variant() {
        let data = json!({
            "@type": "messageChecklistTasksDone",
            "marked_as_done_task_ids": [7],
            "marked_as_not_done_task_ids": [],
        });
        let text = service_text(
            "messageChecklistTasksDone",
            &data,
            false,
            "栗子",
            "",
            &[],
            ServiceChat::default(),
        );
        assert_eq!(
            text,
            fill_mixed(&i18n::tr("TodoTasksCompleted", ""), "栗子", &["1"])
        );
    }

    /// 取消勾选（not-done 分支）：「标记完成」那组为空才走未完成 key。
    #[test]
    fn checklist_done_preview_not_done_branch_uses_not_completed_key() {
        let data = json!({
            "@type": "messageChecklistTasksDone",
            "marked_as_done_task_ids": [],
            "marked_as_not_done_task_ids": [1, 2, 3],
        });
        let text = service_text(
            "messageChecklistTasksDone",
            &data,
            false,
            "栗子",
            "",
            &[],
            ServiceChat::default(),
        );
        assert_eq!(
            text,
            fill_mixed(&i18n::tr("TodoTasksNotCompleted", ""), "栗子", &["3"])
        );
        assert!(!text.contains("服务消息"), "{text}");
    }

    /// 取消勾选（出站）：`TodoTasksNotCompletedOut`。
    #[test]
    fn checklist_done_preview_outgoing_not_done_uses_out_key() {
        let data = json!({
            "@type": "messageChecklistTasksDone",
            "marked_as_done_task_ids": [],
            "marked_as_not_done_task_ids": [1],
        });
        let text = service_text(
            "messageChecklistTasksDone",
            &data,
            true,
            "",
            "",
            &[],
            ServiceChat::default(),
        );
        assert_eq!(
            text,
            fill_mixed(
                &i18n::tr("TodoTasksNotCompletedOut", ""),
                &i18n::tr("You", "你"),
                &["1"]
            )
        );
    }
}
