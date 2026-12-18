//! 机器人「添加到群组或频道」的 App 接线：候选对话过滤、请求发送与回包。
//!
//! 候选对话过滤规则：
//! - 频道：机器人加入频道只能当管理员，因此要求我有「添加管理员」权限；
//! - 群组：机器人得允许进群（userTypeBot.can_join_groups），且我能邀请成员
//!   （管理员 rights.can_invite_users / 群主 / chat.permissions.can_invite_users）；
//! - 未加入（Left）、被封禁（Banned）、私聊 / 秘密聊天 / 收藏 / 自己都不进候选。
//!
//! V1：权限判定只有 bot_target_rights 这一处；UI 只按它的结果渲染，动作到达这里
//! 还会用同一个函数再判一次（第二层防御），不合法就 toast + 日志。
//!
//! 请求 key：profile:act:add_bot:admin:<chat_id> / profile:act:add_bot:member:<chat_id>，
//! 成功回 ok（on_p0_response 分支），失败回 error（同一分支里 toast + 日志）。

use super::*;

use crate::store::membership::{MemberStatus, MembershipStore};
use crate::store::profile::ProfileDialog;
use crate::tdlib::api::td_api as td;
use crate::tdlib::api::TdRequest;
use crate::ui::components::toast;
use crate::ui::pages::profile::{BotAddState, BotTargetChat, ProfileUiAction};
use crate::ui::pages::profile_edit::AdminRights;

/// 候选对话的权限投影（bot_target_rights 的返回值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BotTargetRights {
    pub is_channel: bool,
    pub is_forum: bool,
    /// 我有「添加管理员」权限：频道里的机器人必须走这条。
    pub can_promote: bool,
    /// 我能邀请成员（普通成员看 chat.permissions.can_invite_users）。
    pub can_invite: bool,
}

/// 单个会话的机器人目标权限（V1 唯一判定函数）。
///
/// 返回 None = 这个会话不能作为目标（不是群 / 频道、成员状态未知、已离开、被封禁）。
pub(crate) fn bot_target_rights(
    membership: &MembershipStore,
    item: &ChatItem,
) -> Option<BotTargetRights> {
    if !matches!(item.kind, ChatKind::Group | ChatKind::Channel) {
        return None;
    }
    let status = membership.status_for(item)?;
    // 没拉到成员对象 / 已离开 / 被封禁：都不能往里塞机器人。
    if matches!(
        status,
        MemberStatus::Unknown | MemberStatus::Left | MemberStatus::Banned
    ) {
        return None;
    }
    let (can_promote, can_invite) = match status {
        // 群主 / 频道主本来就有一切权限。
        MemberStatus::Creator { .. } => (true, true),
        MemberStatus::Administrator {
            can_promote_members,
            can_invite_users,
            ..
        } => (can_promote_members, can_invite_users),
        // 普通成员 / 受限成员：能不能邀请人看会话默认权限。
        _ => (
            false,
            membership.chat_can_invite_users(item.id).unwrap_or(false),
        ),
    };
    Some(BotTargetRights {
        is_channel: item.kind == ChatKind::Channel,
        is_forum: item.is_forum,
        can_promote,
        can_invite,
    })
}

/// 按当前会话表 + 成员缓存生成选择器候选（顺序跟随会话列表顺序）。
pub(crate) fn bot_add_candidates(
    chats: &ChatStore,
    membership: &MembershipStore,
    can_join_groups: bool,
) -> Vec<BotTargetChat> {
    let mut targets = Vec::new();
    for chat_id in chats.ordered_ids() {
        let Some(item) = chats.get(chat_id) else {
            continue;
        };
        let Some(rights) = bot_target_rights(membership, item) else {
            continue;
        };
        if rights.is_channel {
            // 频道：没有「添加管理员」权限就列不出来（机器人只能当管理员）。
            if !rights.can_promote {
                continue;
            }
        } else if !can_join_groups || !rights.can_invite {
            continue;
        }
        targets.push(BotTargetChat {
            chat_id: item.id,
            title: item.title.clone(),
            accent: item.accent,
            photo: item.photo.clone(),
            is_channel: rights.is_channel,
            can_promote: rights.can_promote,
            is_forum: rights.is_forum,
        });
    }
    targets
}

/// 按频道 / 群组 / 论坛掩码权限位。
///
/// 频道不支持群组的置顶 / 匿名 / 话题；群组 / 论坛不支持频道的发帖 / 编辑 / 管理私信。
pub(crate) fn bot_add_masked_rights(
    rights: &AdminRights,
    is_channel: bool,
    is_forum: bool,
) -> AdminRights {
    let mut masked = *rights;
    if is_channel {
        masked.can_pin_messages = false;
        masked.is_anonymous = false;
        masked.can_manage_topics = false;
    } else {
        masked.can_post_messages = false;
        masked.can_edit_messages = false;
        masked.can_manage_direct_messages = false;
        if !is_forum {
            masked.can_manage_topics = false;
        }
    }
    masked
}

impl App {
    /// 打开机器人「添加到群组或频道」弹窗（入口：资料页「更多」菜单 / bot 区块按钮）。
    pub(crate) fn open_bot_add(&mut self, bot_user_id: i64) {
        let Some(page) = self.profile_page.as_ref() else {
            toast::error("请先打开机器人资料页");
            return;
        };
        if page.id != bot_user_id || page.kind != ProfileKind::Bot {
            toast::error("机器人资料页已关闭，请重新打开");
            return;
        }
        // 每次打开都重新算候选（对话权限可能变了）：先清掉上一轮的草稿与快照。
        self.profile_ui.bot_add = BotAddState::default();
        self.profile_bot_targets.clear();
        self.profile_dialog = ProfileDialog::BotAddToGroup;
        self.profile_ui.dialog = ProfileDialog::BotAddToGroup;
        self.ensure_bot_add_for_profile();
    }

    /// 弹窗状态按当前资料页收敛：换了机器人（或第一次打开）就重建候选。
    ///
    /// 截图钩子（TD_PROFILE_DIALOG=bot_add）绕过 open_bot_add 直接翻 state.dialog，
    /// 也靠这里把机器人 id / 候选补齐，两种入口只有一条数据通路。
    pub(crate) fn ensure_bot_add_for_profile(&mut self) {
        let seed = self.profile_page.as_ref().and_then(|data| {
            (data.kind == ProfileKind::Bot).then(|| {
                let can_join_groups = data
                    .bot
                    .as_ref()
                    .map(|panel| panel.can_join_groups)
                    .unwrap_or(false);
                (data.id, data.title.clone(), can_join_groups)
            })
        });
        let Some((bot_user_id, bot_name, can_join_groups)) = seed else {
            return;
        };
        if self.profile_ui.bot_add.bot_user_id == bot_user_id {
            return;
        }
        self.profile_bot_targets =
            bot_add_candidates(&self.chats, &self.membership, can_join_groups);
        self.profile_ui.bot_add = BotAddState {
            bot_user_id,
            bot_name,
            ..BotAddState::default()
        };
    }

    /// 弹窗产出的动作：先按当前 chats / membership 再判一次权限，再发请求。
    pub(crate) fn handle_bot_add_action(&mut self, action: ProfileUiAction) {
        let (chat_id, chat_title, rights, as_admin) = match &action {
            ProfileUiAction::AddBotAsMember {
                chat_id,
                chat_title,
            } => (*chat_id, chat_title.clone(), AdminRights::default(), false),
            ProfileUiAction::SaveBotAdminRights {
                chat_id,
                chat_title,
                rights,
                as_admin,
            } => (*chat_id, chat_title.clone(), *rights, *as_admin),
            _ => return,
        };
        let bot_user_id = self.profile_ui.bot_add.bot_user_id;
        if bot_user_id == 0 {
            self.reject_bot_add(&chat_title, "机器人信息已失效，请重新打开资料页");
            return;
        }
        let can_join_groups = self
            .profile_page
            .as_ref()
            .and_then(|data| data.bot.as_ref())
            .map(|panel| panel.can_join_groups)
            .unwrap_or(false);
        // 第二层防御：目标对话必须现在仍然合法（同一判定函数，不信任 UI 快照）。
        let Some(target) = self
            .chats
            .get(chat_id)
            .and_then(|item| bot_target_rights(&self.membership, item))
        else {
            self.reject_bot_add(&chat_title, "这个对话已经不能添加机器人了");
            return;
        };
        // 频道里的机器人只能是管理员；群组按开关走。
        if as_admin || target.is_channel {
            if !target.can_promote {
                self.reject_bot_add(&chat_title, "你没有在该对话添加管理员的权限");
                return;
            }
            let masked = bot_add_masked_rights(&rights, target.is_channel, target.is_forum);
            let key = format!("profile:act:add_bot:admin:{chat_id}");
            let request = td::set_chat_member_status(
                chat_id,
                td::MessageSender::messageSenderUser {
                    user_id: bot_user_id,
                },
                super::group_edit::group_edit_admin_status(&masked),
            );
            self.send_bot_add_request(key, request, &chat_title);
            return;
        }
        if target.is_channel || !can_join_groups || !target.can_invite {
            self.reject_bot_add(&chat_title, "你没有在该对话邀请成员的权限");
            return;
        }
        let key = format!("profile:act:add_bot:member:{chat_id}");
        let request = td::add_chat_member(chat_id, bot_user_id, 0);
        self.send_bot_add_request(key, request, &chat_title);
    }

    /// 入队一条机器人添加请求；重复点击（同一对话在飞）只提示一次。
    fn send_bot_add_request(
        &mut self,
        key: String,
        request: impl Into<TdRequest>,
        chat_title: &str,
    ) {
        if !self.queue.push(key, Priority::High, request) {
            toast::info("正在添加，请稍候…");
            return;
        }
        // V3：请求在飞也要有可见反馈（成功 / 失败回包会再报一次结果）。
        toast::info(format!("正在把机器人添加到「{chat_title}」…"));
    }

    /// 拒绝动作：toast + 日志，并收起弹窗（目标已经不可用，留着也点不动）。
    fn reject_bot_add(&mut self, chat_title: &str, reason: &str) {
        eprintln!("[bot-add] 拒绝添加机器人到「{chat_title}」：{reason}");
        toast::error(reason);
        self.close_bot_add_dialog();
    }

    /// 回包：成功 toast 并关弹窗；error 同一条路径 toast + 日志。
    pub(crate) fn on_bot_add_response(&mut self, kind: &str, extra: &str, update: &Value) {
        let title = self.bot_add_target_title(extra);
        if kind == "error" {
            let code = update.get("code").and_then(Value::as_i64).unwrap_or(0);
            let message = update
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            eprintln!("[bot-add] {extra} 失败：TDLib error {code}: {message}");
            toast::error(format!("添加机器人失败：{message}"));
        } else {
            match title {
                Some(title) => toast::success(format!("已把机器人添加到「{title}」")),
                None => toast::success("已添加机器人"),
            }
        }
        self.close_bot_add_dialog();
    }

    /// 回包 key 只能告诉你 chat_id：标题从候选快照里反查（弹窗关闭后也能查）。
    fn bot_add_target_title(&self, extra: &str) -> Option<String> {
        let chat_id = extra.rsplit(':').next()?.parse::<i64>().ok()?;
        self.profile_bot_targets
            .iter()
            .find(|target| target.chat_id == chat_id)
            .map(|target| target.title.clone())
    }

    /// 关闭机器人添加弹窗并丢弃候选快照。
    pub(crate) fn close_bot_add_dialog(&mut self) {
        self.profile_dialog = ProfileDialog::None;
        self.profile_ui.close_dialog();
        self.profile_bot_targets.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn supergroup_chat(id: i64, is_channel: bool) -> ChatItem {
        ChatItem {
            id,
            title: format!("chat-{id}"),
            kind: if is_channel {
                ChatKind::Channel
            } else {
                ChatKind::Group
            },
            // chat id 是负数（-1001…），supergroup id 取正数（1001…），与 membership_with 对上。
            supergroup_id: Some(-id),
            ..ChatItem::default()
        }
    }

    fn membership_with(supergroup_id: i64, status: Value) -> MembershipStore {
        let mut membership = MembershipStore::default();
        membership.apply_supergroup(&json!({
            "id": supergroup_id,
            "status": status,
            "is_channel": false,
            "member_count": 10,
        }));
        membership
    }

    fn admin_status(can_promote: bool, can_invite: bool) -> Value {
        json!({
            "@type": "chatMemberStatusAdministrator",
            "rights": {
                "can_post_messages": false,
                "can_promote_members": can_promote,
                "can_invite_users": can_invite,
            },
        })
    }

    fn store_with(item: ChatItem) -> ChatStore {
        let mut chats = ChatStore::default();
        chats.insert(item);
        chats
    }

    /// 频道：有「添加管理员」权限才进候选（机器人加入频道只能当管理员）。
    #[test]
    fn channel_admin_needs_promote_permission() {
        let chat = supergroup_chat(-1001, true);
        let with_right = membership_with(1_001, admin_status(true, true));
        let without = membership_with(1_001, admin_status(false, true));
        assert_eq!(
            bot_add_candidates(&store_with(chat.clone()), &with_right, true).len(),
            1
        );
        assert_eq!(
            bot_add_candidates(&store_with(chat), &without, true).len(),
            0
        );
    }

    /// 群组：can_join_groups=false 时一个群组都不列（只能选频道）。
    #[test]
    fn groups_hidden_when_bot_cannot_join_groups() {
        let chat = supergroup_chat(-1002, false);
        let admin = membership_with(1_002, admin_status(true, true));
        assert_eq!(
            bot_add_candidates(&store_with(chat.clone()), &admin, true).len(),
            1
        );
        assert_eq!(
            bot_add_candidates(&store_with(chat), &admin, false).len(),
            0
        );
    }

    /// 已离开（Left）的群组不能作为目标。
    #[test]
    fn left_chat_is_not_a_candidate() {
        let chat = supergroup_chat(-1003, false);
        let left = membership_with(1_003, json!({"@type": "chatMemberStatusLeft"}));
        assert!(bot_add_candidates(&store_with(chat), &left, true).is_empty());
    }

    /// 普通成员：能邀请成员（chat.permissions.can_invite_users）才进候选。
    #[test]
    fn plain_member_needs_chat_invite_permission() {
        let chat = supergroup_chat(-1004, false);
        let member = membership_with(1_004, json!({"@type": "chatMemberStatusMember"}));
        let mut invite_ok = MembershipStore::default();
        invite_ok.apply_supergroup(&json!({
            "id": 1_004,
            "status": {"@type": "chatMemberStatusMember"},
            "is_channel": false,
        }));
        invite_ok.set_chat_can_invite_users(-1004, true);
        assert!(bot_add_candidates(&store_with(chat.clone()), &member, true).is_empty());
        assert_eq!(
            bot_add_candidates(&store_with(chat), &invite_ok, true).len(),
            1
        );
    }

    /// 管理员：can_invite_users 位直接决定群组是否可选（不看 chat.permissions）。
    #[test]
    fn administrator_invite_right_decides_group_candidate() {
        let chat = supergroup_chat(-1005, false);
        let mut membership = membership_with(1_005, admin_status(false, true));
        membership.set_chat_can_invite_users(-1005, false);
        assert_eq!(
            bot_add_candidates(&store_with(chat.clone()), &membership, true).len(),
            1
        );
        let mut cant_invite = membership_with(1_005, admin_status(false, false));
        cant_invite.set_chat_can_invite_users(-1005, true);
        assert!(bot_add_candidates(&store_with(chat), &cant_invite, true).is_empty());
    }

    /// 频道不带上群组位：置顶 / 匿名 / 话题一律清掉。
    #[test]
    fn channel_mask_drops_group_rights() {
        let all_on = AdminRights {
            can_pin_messages: true,
            is_anonymous: true,
            can_manage_topics: true,
            can_post_messages: true,
            ..AdminRights::default()
        };
        let masked = bot_add_masked_rights(&all_on, true, false);
        assert!(!masked.can_pin_messages);
        assert!(!masked.is_anonymous);
        assert!(!masked.can_manage_topics);
        assert!(masked.can_post_messages);
    }

    /// 群组不带上频道位：发帖 / 编辑 / 管理私信一律清掉；普通群没有话题位。
    #[test]
    fn group_mask_drops_channel_rights() {
        let all_on = AdminRights {
            can_post_messages: true,
            can_edit_messages: true,
            can_manage_direct_messages: true,
            can_pin_messages: true,
            can_manage_topics: true,
            ..AdminRights::default()
        };
        let masked = bot_add_masked_rights(&all_on, false, false);
        assert!(!masked.can_post_messages);
        assert!(!masked.can_edit_messages);
        assert!(!masked.can_manage_direct_messages);
        assert!(!masked.can_manage_topics);
        assert!(masked.can_pin_messages);
        // 论坛群保留话题位。
        assert!(bot_add_masked_rights(&all_on, false, true).can_manage_topics);
    }
}
