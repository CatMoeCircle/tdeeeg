//! 会话列表状态机：TDLib `updateChat*` → `ChatItem`。
//!
//! 会话数据集中在一个结构中，按单一更新路径处理，不经过 IPC 中转。

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::Value;

use super::membership::SupergroupInfo;
use super::models::{
    chat_from_json, ChatItem, ChatKind, MessageSenderId, SecretChatInfo, UserInfo,
};

#[derive(Default)]
pub struct ChatStore {
    items: BTreeMap<i64, ChatItem>,
    /// 云端收件箱已读边界；缺项表示尚未收到，0 表示云端明确尚未读过。
    last_read_inbox_message_ids: HashMap<i64, i64>,
    /// 云端**发件箱**已读边界（`updateChatReadOutbox.last_read_outbox_message_id`）：
    /// 自己发出的消息 `id <= 它` 就是对方已读（双勾）。
    ///
    /// message 构造器里根本没有这个字段：双勾永远画不出来，只能看到一个勾。
    last_read_outbox_message_ids: HashMap<i64, i64>,
    /// 排序索引：`(order, id)` 升序集合，**倒着迭代**就是「order 大的在前」。
    ///
    /// 每条 update 落位是 O(log n)，读取时不再排序；`order == 0` 表示不在任何
    /// 列表里，不进索引。
    order_index: RefCell<BTreeSet<(i64, i64)>>,
    /// chat_id → 当前写进索引的 order（0 / 缺省 = 不在索引里），用于 O(log n) 摘旧位置。
    order_of: RefCell<HashMap<i64, i64>>,
    /// 数据版本号：写入只置脏，**下一次读取时**才前进一次。UI 侧按它缓存
    /// 「分组过滤 + 搜索」的结果，数据不变时一帧只读缓存（
    /// WindowedCollection 是同一思路）。
    revision: Cell<u64>,
    /// 都把版本号 +1（UI 一帧只读一次，等于白跳）；现在把同一帧里的多次写入
    /// 合并成一次版本变化，同步期缓存不会被同帧反复失效。
    revision_dirty: Cell<bool>,
    /// （真实账号同步时一帧几十上百次 × 上千会话），现在只在 `reindex` 里按
    /// 「archived 且 order != 0」做集合增删，计数 O(1)，判定条件与 `archived()` 一致。
    archived_ids: RefCell<HashSet<i64>>,
    archived_count: Cell<usize>,
    /// user_id → 会话 id：updateUser 只刷新相关会话，不再全表扫描。
    ///
    /// 登录后 TDLib 会连续推上千条 updateUser（在线状态 / 头像 / 名字），
    /// 每次 O(会话数) 扫描是冷启动卡顿的主要来源之一。
    by_user: HashMap<i64, Vec<i64>>,
    /// 最后一条消息发送者 user_id → 会话 id（群组预览的发送者名）。
    by_sender: HashMap<i64, Vec<i64>>,
    /// 最后一条消息的发送者会话 id → 会话 id（频道 / 群组身份）。
    by_sender_chat: HashMap<i64, Vec<i64>>,
    /// secret chat id → 加密状态快照（`getSecretChat` 回包 / `updateSecretChat`）。
    ///
    /// TDLib 文档：`updateSecretChat` **保证在 secret chat id 出现在会话之前到达**。
    /// 那时还没有会话行可以按 id 对号，所以先按 secret chat id 缓存；
    /// `updateNewChat` / `getChat` 落地时由 [Self::apply_cached_secret_chat] 回填。
    secret_chats: HashMap<i32, SecretChatInfo>,
    /// 自己的 user id（getMe 到达后写入）。
    ///
    /// TDLib 把「和自己的私聊」当成普通 `chatTypePrivate` 下发：标题是自己的名字、
    /// 头像也是自己的照片，**不会**给 "Saved Messages"。只有知道自己的 id 才能把它
    /// 识别成收藏夹。
    self_user_id: Cell<Option<i64>>,
}

/// `chatPosition.source` 的三个标记（右击菜单过滤用）。
#[derive(Clone, Copy, Default)]
struct PositionSourceFlags {
    has_source: bool,
    is_public_service_announcement: bool,
    is_mtproto_proxy: bool,
}

/// 把一条 `chatPosition` 落到会话上（主列表 / 归档 / 聊天文件夹各写各的字段）。
///
/// TDLib 每个 chat list 的 `order` / `is_pinned` 都是**独立编号**：
/// - 主列表 / 归档写 `order` / `pinned` / `archived`；
/// - 聊天文件夹写 `folder_ids` + `folder_positions`，**不能**覆盖主列表的排序值，
///   否则分组里的顺序会被主列表带乱，分组内单独置顶的图钉也会丢。
///
/// `order == 0` 表示会话被移出该 list。离开事件不能顺手清掉另一个 list 的状态：
/// 归档 / 主列表切换的两条 update 到达顺序不固定。
fn apply_list_position(
    item: &mut ChatItem,
    list: &str,
    folder_id: i32,
    order: i64,
    pinned: bool,
    flags: PositionSourceFlags,
) {
    match list {
        "chatListMain" => {
            // 「全部对话」只看 chatListMain 位置：order != 0 才算在列表里。
            item.in_main = order != 0;
            if order != 0 {
                item.order = order;
                item.pinned = pinned;
                item.archived = false;
            } else if !item.archived {
                // 真正离开主列表且没有归档位置接管：从主列表索引摘掉。
                item.order = 0;
            }
            apply_source_flags(item, flags);
        }
        "chatListArchive" => {
            if order != 0 {
                item.order = order;
                item.archived = true;
                item.in_main = false;
                item.pinned = pinned;
            } else {
                // 离开归档列表（`SetOrder(list, 0)`）：必须清掉归档标记
                // 否则会话会永远挂在归档里。order / 置顶留给主列表位置接管。
                item.archived = false;
            }
            apply_source_flags(item, flags);
        }
        "chatListFolder" if folder_id != 0 => {
            item.set_folder_position(folder_id, order, pinned);
            if flags.has_source {
                apply_source_flags(item, flags);
            }
        }
        _ => {}
    }
}

fn apply_source_flags(item: &mut ChatItem, flags: PositionSourceFlags) {
    item.has_position_source = flags.has_source;
    item.is_public_service_announcement = flags.is_public_service_announcement;
    item.is_mtproto_proxy = flags.is_mtproto_proxy;
}

impl ChatStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, id: i64) -> Option<&ChatItem> {
        self.items.get(&id)
    }

    /// 本地乐观更新会话的屏蔽状态（解除屏蔽请求已发出）。
    pub fn set_blocked(&mut self, id: i64, blocked: bool) {
        self.with(id, |item| item.blocked = blocked);
    }

    /// 更新 / 清空会话操作栏（「添加联系人 / 屏蔽用户」的唯一数据源）。
    pub fn set_action_bar(&mut self, id: i64, action_bar: crate::store::models::ChatActionBarInfo) {
        self.with(id, |item| item.action_bar = action_bar);
    }

    /// 按 user_id 找私聊会话。
    ///
    /// 全局搜索里的用户行是客户端临时负 id（-user_id），右击菜单必须换成
    /// 真实会话才能发 TDLib 请求。by_user 在 insert / apply 时增量维护，
    /// 同一用户理论上只有一个私聊会话，取第一个正 id 即可。
    pub fn chat_for_user(&self, user_id: i64) -> Option<&ChatItem> {
        self.by_user
            .get(&user_id)?
            .iter()
            .filter_map(|id| self.items.get(id))
            .find(|item| item.id > 0)
    }

    /// 数据版本号：供 UI 侧缓存「分组过滤 + 搜索」的结果。
    ///
    /// 惰性前进：写入只置脏，读取时合并成一次变化。同一帧里的 N 次写入
    /// 只让缓存失效一次，同步期不会出现「版本号每 update 都跳」的放大。
    pub fn revision(&self) -> u64 {
        if self.revision_dirty.replace(false) {
            self.revision.set(self.revision.get().wrapping_add(1));
        }
        self.revision.get()
    }

    /// 按 order 倒序的全部会话 id（索引里只有 order != 0 的会话）。
    ///
    /// O(n) 但**不排序**：索引本身是 `(order, id)` 升序，倒着取就是目标顺序。
    pub fn ordered_ids(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self
            .order_index
            .borrow()
            .iter()
            .rev()
            .map(|(_, id)| *id)
            .collect();
        // 冷启动时 TDLib 可能还没有推任何 position；order == 0 的会话不能直接丢掉，
        // 否则列表会整块空白。没有排序值的按「置顶 → 最后消息时间」接在后面。
        let indexed: std::collections::HashSet<i64> = ids.iter().copied().collect();
        let mut rest: Vec<&ChatItem> = self
            .items
            .values()
            .filter(|item| !indexed.contains(&item.id))
            .collect();
        rest.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(b.last_message_date.cmp(&a.last_message_date))
        });
        ids.extend(rest.into_iter().map(|item| item.id));
        ids
    }

    /// 按 order 倒序回调每条会话。
    ///
    /// 过滤型视图（分组 / 搜索 / 未读汇总）只要遍历一次：用这个接口就不必先
    /// `ordered_ids()` 收集 n 个 id 再逐条 `get`，省一次 n 元素分配与一轮重复查表。
    pub fn for_each_ordered(&self, mut f: impl FnMut(&ChatItem)) {
        let index = self.order_index.borrow();
        for (_, id) in index.iter().rev() {
            if let Some(item) = self.items.get(id) {
                f(item);
            }
        }
    }

    /// 把某个会话在索引里的位置同步成它当前的 order（0 = 摘出索引）。
    ///
    /// 先按记下来的旧 order 删、
    /// 再按新 order 插，两边都是 O(log n)，永远不需要整表重排。
    fn reindex(&self, id: i64) {
        let (order, archived) = self
            .items
            .get(&id)
            .map(|item| (item.order, item.archived))
            .unwrap_or((0, false));
        let mut order_of = self.order_of.borrow_mut();
        let previous = order_of.remove(&id).unwrap_or(0);
        if previous != 0 {
            self.order_index.borrow_mut().remove(&(previous, id));
        }
        if order != 0 {
            self.order_index.borrow_mut().insert((order, id));
            order_of.insert(id, order);
        }
        // 归档计数增量维护（判定条件与 archived() 相同：只看 archived）。
        let mut archived_ids = self.archived_ids.borrow_mut();
        if archived_ids.remove(&id) {
            self.archived_count
                .set(self.archived_count.get().saturating_sub(1));
        }
        if archived {
            archived_ids.insert(id);
            self.archived_count.set(self.archived_count.get() + 1);
        }
    }

    /// 数据变了：只置脏，版本号在下一次读取时前进（见 `revision`）。
    fn bump(&self) {
        self.revision_dirty.set(true);
    }

    /// 按 order 倒序（TDLib 中 order 越大越靠前）。
    pub fn sorted(&self) -> Vec<&ChatItem> {
        self.ordered_ids()
            .into_iter()
            .filter_map(|id| self.items.get(&id))
            .collect()
    }

    /// 归档列表（真实链路）：按归档位置排序。
    pub fn archived(&self) -> Vec<ChatItem> {
        let mut list: Vec<ChatItem> = self
            .items
            .values()
            .filter(|item| item.archived)
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(b.order.cmp(&a.order))
                .then(b.last_message_date.cmp(&a.last_message_date))
        });
        list
    }

    /// 按归档排序的会话 id（顺序与 `archived()` 一致）。
    ///
    /// `archived()` 每次都要克隆整表 `ChatItem`（正文 / 头像 / 文件夹标签）；归档页虚拟化后
    /// 只需要 id：渲染可见行时再按 id 取引用，滚动时不再整表克隆。
    pub fn archived_ids(&self) -> Vec<i64> {
        let mut rows: Vec<(bool, i64, i64, i64)> = self
            .items
            .values()
            .filter(|item| item.archived)
            .map(|item| (item.pinned, item.order, item.last_message_date, item.id))
            .collect();
        rows.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(b.2.cmp(&a.2)));
        rows.into_iter().map(|row| row.3).collect()
    }

    /// 某个聊天文件夹 list 的会话 id，按该 list 自己的位置排序。
    ///
    /// TDLib 每个 chat list 的 order 都是独立编号（文档：按 (order, chat.id) 倒序），
    /// 分组必须用自己的 `folder_positions`，不能拿主列表的 `order` 顶替 —— 否则
    /// 分组里的顺序会跟主列表一样，分组内单独置顶的会话也不在顶部。
    /// 置顶排在最前（分组内的置顶是独立状态）；没有位置信息的成员（冷启动只拿到
    /// `chat_lists`）按置顶 → 最后消息时间兜底，与 `ordered_ids` 的兜底一致。
    pub fn folder_ordered_ids(&self, folder_id: i32) -> Vec<i64> {
        // (pinned, order, date, id)：先置顶、再按该 list 的 order 倒序。
        let mut ranked: Vec<(bool, i64, i64, i64)> = Vec::new();
        // 只在 `chat_lists` 里出现过、还没有位置的成员：(pinned, date, id)。
        let mut rest: Vec<(bool, i64, i64)> = Vec::new();
        for item in self.items.values() {
            if item.archived || !item.folder_ids.contains(&folder_id) {
                continue;
            }
            match item.folder_position(folder_id) {
                Some(position) => ranked.push((
                    position.pinned,
                    position.order,
                    item.last_message_date,
                    item.id,
                )),
                None => rest.push((item.pinned, item.last_message_date, item.id)),
            }
        }
        ranked.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(b.1.cmp(&a.1))
                .then(b.2.cmp(&a.2))
                .then(b.3.cmp(&a.3))
        });
        rest.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(b.2.cmp(&a.2)));
        ranked
            .into_iter()
            .map(|row| row.3)
            .chain(rest.into_iter().map(|row| row.2))
            .collect()
    }

    /// 归档会话数（`reindex` 增量维护，O(1)；不再是每次更新全表扫描）。
    pub fn archived_count(&self) -> usize {
        self.archived_count.get()
    }

    /// 记下自己的 user id，并把已有的「和自己私聊」立刻标成收藏夹。
    ///
    /// getMe 可能早于或晚于会话列表到达：这里同时处理已存在的会话，
    /// 之后新增的会话在 `apply` / `insert` 里按同一个规则归一化。
    pub fn set_self_user(&mut self, user_id: i64) {
        if self.self_user_id.get() == Some(user_id) {
            return;
        }
        self.self_user_id.set(Some(user_id));
        let ids: Vec<i64> = self
            .items
            .values()
            .filter(|item| item.user_id == Some(user_id))
            .map(|item| item.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        for id in ids {
            if let Some(item) = self.items.get_mut(&id) {
                Self::normalize_saved(item);
            }
        }
        self.bump();
    }

    /// 语言包切换后重新本地化收藏夹标题（收藏夹标题由客户端生成，不是 TDLib 下发）。
    pub fn relocalize_saved(&mut self) {
        let mut changed = false;
        for item in self.items.values_mut() {
            if item.kind == ChatKind::Saved {
                let title = crate::i18n::tr("SavedMessages", "我的收藏");
                if item.title != title {
                    item.title = title;
                    changed = true;
                }
            }
        }
        if changed {
            self.bump();
        }
    }

    /// `updateUser` 到达后刷新私聊在线状态、资料页状态和群组发送者名。
    ///
    /// 只遍历索引指向的会话（而不是整张表）；索引里可能有失效条目，
    /// 所以每条都按当前字段复核一次，失效条目自然被跳过。
    pub fn apply_user(&mut self, user: &UserInfo) {
        let display = user.display();
        let status = user.status_text(crate::store::models::unix_now());
        // 只有真的改到某个会话才让 UI 缓存失效：同步期大量 updateUser 指向
        let mut changed = false;
        let ids = self.by_user.get(&user.id).cloned().unwrap_or_default();
        for id in ids {
            let Some(item) = self.items.get_mut(&id) else {
                continue;
            };
            if item.user_id != Some(user.id) {
                continue;
            }
            if item.online != user.online {
                item.online = user.online;
                changed = true;
            }
            if item.status_text != status {
                item.status_text = status.clone();
                changed = true;
            }
            if item.deleted != user.deleted {
                item.deleted = user.deleted;
                changed = true;
            }
            // 已注销账户的 TDLib chat.title 是空串；已有数据可能已经写入了「用户 <id>」
            // 兜底，这里必须用 HiddenName 覆盖，不能只在标题为空时更新。
            if (user.deleted || item.title.is_empty()) && item.title != display {
                item.title = display.clone();
                changed = true;
            }
            // 用户对象是整份快照：profile_photo 变成 null 时也要清掉旧头像。
            let next = user.photo.clone();
            if item.photo.as_ref() != next.as_ref() {
                item.photo = next;
                changed = true;
            }
            // 认证 / 会员 / emoji 状态：chat 对象不带用户的这些字段（私聊名称后的
            // 蓝 V、机构认证 emoji、Premium 星标、自定义 emoji 状态全由用户对象补）。
            let verification = user.verification;
            if item.verified != verification.is_verified {
                item.verified = verification.is_verified;
                changed = true;
            }
            if item.scam != verification.is_scam {
                item.scam = verification.is_scam;
                changed = true;
            }
            if item.fake != verification.is_fake {
                item.fake = verification.is_fake;
                changed = true;
            }
            if item.verification_icon != verification.custom_icon_emoji_id {
                item.verification_icon = verification.custom_icon_emoji_id;
                changed = true;
            }
            if item.emoji_status != user.emoji_status {
                item.emoji_status = user.emoji_status;
                changed = true;
            }
            if item.premium != user.is_premium {
                item.premium = user.is_premium;
                changed = true;
            }
            // bot 会话在 TDLib 里也是 `chatTypePrivate`：解析会话时只能先当私聊，
            // 拿到 user 对象才知道对方是 `userTypeBot`。这里纠正种类，资料页 `for_chat`
            // 才能直接落到 Bot 分支（「打开 Mini App」入口 / 机器人页头副标题）。
            let synced = match (item.kind, user.is_bot) {
                (ChatKind::Private, true) => Some(ChatKind::Bot),
                (ChatKind::Bot, false) => Some(ChatKind::Private),
                _ => None,
            };
            if let Some(kind) = synced {
                item.kind = kind;
                changed = true;
            }
        }
        let sender_ids = self.by_sender.get(&user.id).cloned().unwrap_or_default();
        for id in sender_ids.iter().copied() {
            let Some(item) = self.items.get_mut(&id) else {
                continue;
            };
            if item.last_sender_id == user.id
                && !item.outgoing
                && item.sender.as_deref() != Some(display.as_str())
            {
                item.sender = Some(display.clone());
                changed = true;
            }
        }
        for id in sender_ids {
            self.refresh_service_preview(id);
        }
        if changed {
            // 昵称 / 在线状态 / 头像都会改会话行（昵称还影响搜索过滤）：让 UI 缓存失效。
            self.bump();
        }
    }

    /// 插入或覆盖一条会话（示例数据、测试与真实链路共用）。
    pub fn insert(&mut self, mut item: ChatItem) {
        let id = item.id;
        if item.user_id.is_some() && item.user_id == self.self_user_id.get() {
            Self::normalize_saved(&mut item);
        }
        self.items.insert(id, item);
        self.apply_cached_secret_chat(id);
        self.reindex(id);
        self.bump();
        self.index_user(id);
        self.index_sender(id);
    }

    /// 查询 TDLib 下发的收件箱已读边界；不会从 unread_count 或最后一条消息推断。
    pub fn last_read_inbox_message_id(&self, chat_id: i64) -> Option<i64> {
        self.last_read_inbox_message_ids.get(&chat_id).copied()
    }

    /// 查询 TDLib 下发的发件箱已读边界（对方读到我发的第几条）。
    pub fn last_read_outbox_message_id(&self, chat_id: i64) -> Option<i64> {
        self.last_read_outbox_message_ids.get(&chat_id).copied()
    }

    /// 写入 updateNewChat / getChat 的原始快照，同时保留 ChatItem 未建模的已读边界。
    /// 缺少边界的局部快照不会清除已知值。
    pub fn insert_from_json(&mut self, chat: &Value, users: &HashMap<i64, UserInfo>) -> bool {
        let Some(item) = chat_from_json(chat) else {
            return false;
        };
        if let Some(message_id) = super::models::int_field(chat, "last_read_inbox_message_id") {
            self.last_read_inbox_message_ids.insert(item.id, message_id);
        }
        if let Some(message_id) = super::models::int_field(chat, "last_read_outbox_message_id") {
            self.last_read_outbox_message_ids
                .insert(item.id, message_id);
        }
        self.insert_with_users(item, users);
        true
    }

    /// 写入已经解析好的会话快照，并补齐用户/发送者/服务消息索引。
    /// 直接写入已解析的会话快照，避免深层 last_message JSON 递归克隆。
    pub fn insert_with_users(&mut self, mut item: ChatItem, users: &HashMap<i64, UserInfo>) {
        let id = item.id;
        if item.user_id.is_some() && item.user_id == self.self_user_id.get() {
            Self::normalize_saved(&mut item);
        }
        self.items.insert(id, item);
        self.apply_cached_secret_chat(id);
        self.apply_user_to(id, users);
        self.reindex(id);
        self.bump();
        self.index_user(id);
        self.index_sender(id);
        self.refresh_service_preview(id);
        self.refresh_sender_chat_dependents(id);
        // 用户对象可能先于会话到达（例如另一个会话先加载过这个人）：插入时补一次
        // 认证 / 会员 / emoji 状态，否则 chat_meta_bootstrap 看到用户已在缓存就跳过，
        // 会话行的徽标会永远为空。
        let cached_user = self
            .items
            .get(&id)
            .and_then(|item| item.user_id)
            .and_then(|user_id| users.get(&user_id))
            .cloned();
        if let Some(user) = cached_user {
            self.apply_user(&user);
        }
    }

    /// 清空（重建 TDLib 客户端时用，避免旧账号的会话残留）。
    pub fn clear(&mut self) {
        self.items.clear();
        self.last_read_inbox_message_ids.clear();
        self.last_read_outbox_message_ids.clear();
        self.order_index.borrow_mut().clear();
        self.order_of.borrow_mut().clear();
        self.archived_ids.borrow_mut().clear();
        self.archived_count.set(0);
        self.bump();
        self.by_user.clear();
        self.by_sender.clear();
        self.by_sender_chat.clear();
        self.secret_chats.clear();
    }

    /// 更新某个超级群的公开用户名状态，供会话菜单过滤使用。
    pub fn set_supergroup_public(&mut self, supergroup_id: i64, is_public: bool) {
        let mut changed = false;
        for item in self.items.values_mut() {
            if item.supergroup_id == Some(supergroup_id) && item.is_public != Some(is_public) {
                item.is_public = Some(is_public);
                changed = true;
            }
        }
        if changed {
            self.bump();
        }
    }

    /// 超级群信息（getSupergroup 回复 / updateSupergroup）落进会话行。
    ///
    /// TDLib 的 chat 对象不带认证 / 论坛 / 频道私信这类字段，列表名称后的
    /// 机构认证、蓝 V、DIRECT 标与话题圆角都靠 supergroup 对象补齐
    /// （由 ensureChatVerificationLoaded 拉取，这里在回包时整体回填）。
    pub fn apply_supergroup(&mut self, supergroup_id: i64, info: &SupergroupInfo) {
        let mut changed = false;
        for item in self.items.values_mut() {
            if item.supergroup_id != Some(supergroup_id) {
                continue;
            }
            if item.is_forum != info.is_forum {
                item.is_forum = info.is_forum;
                changed = true;
            }
            if item.is_direct_messages_group != info.is_direct_messages_group {
                item.is_direct_messages_group = info.is_direct_messages_group;
                changed = true;
            }
            let verification = info.verification;
            if item.verified != verification.is_verified {
                item.verified = verification.is_verified;
                changed = true;
            }
            if item.scam != verification.is_scam {
                item.scam = verification.is_scam;
                changed = true;
            }
            if item.fake != verification.is_fake {
                item.fake = verification.is_fake;
                changed = true;
            }
            if item.verification_icon != verification.custom_icon_emoji_id {
                item.verification_icon = verification.custom_icon_emoji_id;
                changed = true;
            }
            if item.is_public != Some(info.is_public) {
                item.is_public = Some(info.is_public);
                changed = true;
            }
            item.supergroup_meta_applied = true;
        }
        if changed {
            self.bump();
        }
    }

    /// `updateChatEmojiStatus`：超级群 / 频道自己的 emoji 状态变了。
    pub fn set_chat_emoji_status(&mut self, chat_id: i64, emoji_status: Option<i64>) {
        let changed = self
            .items
            .get_mut(&chat_id)
            .map(|item| {
                let changed = item.emoji_status != emoji_status;
                item.emoji_status = emoji_status;
                changed
            })
            .unwrap_or(false);
        if changed {
            self.bump();
        }
    }

    /// 写入 `chat.view_as_topics`（论坛群「话题在对话列表展开」开关）。
    pub fn set_view_as_topics(&mut self, chat_id: i64, value: bool) {
        let changed = self
            .items
            .get_mut(&chat_id)
            .map(|item| {
                let changed = item.view_as_topics != Some(value);
                item.view_as_topics = Some(value);
                changed
            })
            .unwrap_or(false);
        if changed {
            self.bump();
        }
    }

    /// 写入一条秘密聊天的加密状态（`getSecretChat` 回包 / `updateSecretChat`）。
    ///
    /// chat 对象本身不带 state，只能按 `secret_chat_id` 对号：会话已经在 store 里就
    /// 当场刷新底栏状态条；还没进 store 就先缓存，等会话落地时回填（TDLib 保证
    /// `updateSecretChat` 在 secret chat id 出现在会话之前到达）。
    ///
    /// 状态没变化时不 bump 版本号：同步期重复推送不应让列表过滤缓存白白失效。
    pub fn apply_secret_chat(&mut self, secret_chat_id: i32, info: SecretChatInfo) {
        if secret_chat_id == 0 {
            return;
        }
        if self.secret_chats.insert(secret_chat_id, info) == Some(info) {
            return;
        }
        let mut changed = false;
        for item in self.items.values_mut() {
            if item.secret_chat_id != Some(secret_chat_id) {
                continue;
            }
            if item.secret_chat_state != info.state {
                item.secret_chat_state = info.state;
                changed = true;
            }
            if item.secret_chat_is_outbound != info.is_outbound {
                item.secret_chat_is_outbound = info.is_outbound;
                changed = true;
            }
        }
        if changed {
            self.bump();
        }
    }

    /// 把缓存里的秘密聊天状态回填到刚插入的会话（`insert*` 内部调用）。
    ///
    /// 只拷字段不 bump：调用方（insert / insert_with_users）本来就会 bump 一次。
    fn apply_cached_secret_chat(&mut self, id: i64) {
        let Some(secret_chat_id) = self.items.get(&id).and_then(|item| item.secret_chat_id) else {
            return;
        };
        let Some(info) = self.secret_chats.get(&secret_chat_id).copied() else {
            return;
        };
        let Some(item) = self.items.get_mut(&id) else {
            return;
        };
        item.secret_chat_state = info.state;
        item.secret_chat_is_outbound = info.is_outbound;
    }

    /// 删除一条会话并同步摘掉排序 / 归档 / 发送者索引。
    pub fn remove(&mut self, id: i64) -> Option<ChatItem> {
        self.last_read_inbox_message_ids.remove(&id);
        self.last_read_outbox_message_ids.remove(&id);
        let item = self.items.remove(&id)?;
        // reindex 在条目缺失时会把旧 order 与归档计数一并摘掉。
        self.reindex(id);
        for ids in self.by_user.values_mut() {
            ids.retain(|candidate| *candidate != id);
        }
        for ids in self.by_sender.values_mut() {
            ids.retain(|candidate| *candidate != id);
        }
        for ids in self.by_sender_chat.values_mut() {
            ids.retain(|candidate| *candidate != id);
        }
        self.bump();
        Some(item)
    }

    /// 用 `getChats` 的有序 id 校准列表归属，并给**没有位置**的会话补一个排序值。
    ///
    /// TDLib 只在会话位置变化时才推 `updateChatPosition`，冷启动或数据已完整时可能
    /// 一条都不推，此时 `order` 全是 0、列表会被过滤成空 —— 所以需要 `getChats` 兜底。
    /// 但位置一旦存在就是权威的，**不能**再用「页内序号」覆盖它：
    /// TDLib 的 `chatPosition.order ≈ last_message_date * 2^32`
    /// （实际 1796126881 → 7.71e18，置顶会话再高一个固定段 9.2e18）。
    /// 位置生成必须保留这个时间尺度与置顶高段，不能使用页内序号伪造 order，
    /// 否则新位置会盖过置顶段，主列表排序和图钉位置都会失真。
    ///
    /// 现在只做一件事：本次页内的会话按 `getChats` 结果标归档归属，并给
    /// `order == 0`（没有位置）的**页内成员**补 `last_message_date * 2^32` 的
    /// 同尺度兜底值（和真实位置混排时仍按时间落位，也不会盖过真实位置）。
    ///
    /// 页外会话一律不动：`chat.positions` / `position.list` 才是「这个会话属于哪个
    /// list」的唯一依据，没有 `chatListMain` 位置的会话（已从列表删除、只存在于本地库、
    /// 只属于归档 / 某个分组）不能被兜底值塞回主列表 —— 否则列表底部会冒出
    /// 「根本不在列表里的会话」，未读数也会被它们算进去。
    pub fn apply_list_order(&mut self, chat_ids: &[i64], archived: bool) {
        if chat_ids.is_empty() {
            return;
        }
        let mut touched: Vec<i64> = Vec::with_capacity(chat_ids.len());
        for chat_id in chat_ids {
            let Some(item) = self.items.get_mut(chat_id) else {
                continue;
            };
            item.archived = archived;
            // `getChats` 只返回该 list 的成员：主列表页 = 在 chatListMain，归档页 = 不在。
            item.in_main = !archived;
            if item.order == 0 {
                item.order = super::models::fallback_order(item.last_message_date);
            }
            touched.push(*chat_id);
        }
        for chat_id in touched {
            self.reindex(chat_id);
        }
        self.bump();
    }

    /// 维护 user_id 索引（幂等：同一会话不会重复入表）。
    fn index_user(&mut self, chat_id: i64) {
        let Some(user_id) = self.items.get(&chat_id).and_then(|item| item.user_id) else {
            return;
        };
        let ids = self.by_user.entry(user_id).or_default();
        if !ids.contains(&chat_id) {
            ids.push(chat_id);
        }
    }

    /// 维护「最后一条消息发送者」索引（updateChatLastMessage 会换发送者）。
    fn index_sender(&mut self, chat_id: i64) {
        let Some(item) = self.items.get(&chat_id) else {
            return;
        };
        let sender_id = item.last_sender_id;
        let sender_chat_id = item.last_sender_chat_id;
        if sender_id != 0 {
            let ids = self.by_sender.entry(sender_id).or_default();
            if !ids.contains(&chat_id) {
                ids.push(chat_id);
            }
        }
        if sender_chat_id != 0 {
            let ids = self.by_sender_chat.entry(sender_chat_id).or_default();
            if !ids.contains(&chat_id) {
                ids.push(chat_id);
            }
        }
    }

    /// 用当前会话表补全「以频道 / 群组身份发送」的发送者名。
    fn refresh_sender_chat(&mut self, chat_id: i64, sender_chat_id: i64) {
        if sender_chat_id == 0 {
            return;
        }
        let title = self
            .items
            .get(&sender_chat_id)
            .map(|chat| chat.title.trim().to_owned())
            .unwrap_or_default();
        let Some(item) = self.items.get_mut(&chat_id) else {
            return;
        };
        if item.last_sender_chat_id != sender_chat_id {
            return;
        }
        item.sender = if !item.outgoing && sender_chat_id != chat_id && !title.is_empty() {
            Some(title)
        } else {
            None
        };
    }

    /// 服务消息预览要用发送者名 / 频道标题；相关名字变化后重算列表文案。
    fn refresh_service_preview(&mut self, chat_id: i64) {
        let Some(item) = self.items.get(&chat_id) else {
            return;
        };
        let Some(service) = item.last_service.as_ref() else {
            return;
        };
        let actor = if item.outgoing {
            String::new()
        } else if let Some(sender) = item
            .sender
            .as_deref()
            .map(str::trim)
            .filter(|sender| !sender.is_empty())
        {
            sender.to_owned()
        } else if item.last_sender_chat_id == chat_id {
            item.title.clone()
        } else {
            String::new()
        };
        // 服务消息的自我加入文案与消息气泡共用同一套 分支：列表层也要
        // 把会话类型、发送者与当前账号 id 一起传下去，否则超级群里自己的
        // messageChatAddMembers 会被渲染成「你 添加了 某位成员」。
        // `messageChatAddMembers` 的 content 里只有 member_user_ids，发送者身份
        // 在列表快照里单独保存（last_sender_id）；频道身份是 chat id，不是 user。
        let chat_kind = super::service_text::ServiceChat {
            is_channel: item.kind == ChatKind::Channel,
            is_supergroup: item.supergroup_id.is_some() && item.kind != ChatKind::Channel,
            is_secret: item.kind == ChatKind::Secret,
            sender_user_id: if item.last_sender_chat_id != 0 {
                0
            } else {
                item.last_sender_id
            },
            self_user_id: self.self_user_id.get().unwrap_or(0),
        };
        let text = super::service_text::service_text(
            &service.kind,
            &service.data,
            item.outgoing,
            &actor,
            &service.text,
            &item.last_service_member_names,
            chat_kind,
        );
        let Some(item) = self.items.get_mut(&chat_id) else {
            return;
        };
        if item.last_message != text {
            item.last_message = text;
            self.bump();
        }
    }

    /// 某个频道 / 群组的标题或资料到达后，刷新所有引用它作为发送者的会话。
    fn refresh_sender_chat_dependents(&mut self, sender_chat_id: i64) {
        let ids = self
            .by_sender_chat
            .get(&sender_chat_id)
            .cloned()
            .unwrap_or_default();
        for chat_id in ids {
            self.refresh_sender_chat(chat_id, sender_chat_id);
            self.refresh_service_preview(chat_id);
        }
    }

    /// 灌入 `mock::mock_chats()` 的示例会话；返回插入条数（只有 demo 构建有示例数据）。
    #[cfg(feature = "demo")]
    pub fn load_mock(&mut self) -> usize {
        let mut items = super::mock::mock_chats();
        // 话题演示会话（三种布局 + 频道私信）：与主列表一起排序展示。
        items.extend(super::mock_topics::demo_topic_chats());
        let count = items.len();
        for mut item in items {
            // 示例数据都算在 chatListMain 里（demo 的「全部」标签是 FolderSource::Main）；
            // 不置位的话「全部对话」在 demo 构建里会被成员过滤成空。
            item.in_main = true;
            self.insert(item);
        }
        count
    }

    /// 把「和自己的私聊」标成收藏夹。
    ///
    /// TDLib 不会下发 Saved Messages 这个身份：self 私聊的 `chat.type` 就是普通
    /// `chatTypePrivate`，标题是自己的名字。判定只能靠「user_id == 自己的 id」
    /// 标题读 TDLib
    /// 语言包里的 SavedMessages，和会话页头 / 列表保持一致。
    fn normalize_saved(item: &mut ChatItem) {
        if item.kind != ChatKind::Private {
            return;
        }
        item.kind = ChatKind::Saved;
        item.title = crate::i18n::tr("SavedMessages", "我的收藏");
    }

    /// 应用一条 TDLib 更新；返回是否改动了会话列表。
    ///
    /// 入站只走 JSON 实现（不经过 typed 类型）。
    pub fn apply(&mut self, update: &Value, users: &HashMap<i64, UserInfo>) -> bool {
        self.apply_legacy(update, users)
    }

    /// JSON 实现：按 @type 字符串 + pointer 处理入站更新。
    fn apply_legacy(&mut self, update: &Value, users: &HashMap<i64, UserInfo>) -> bool {
        let Some(kind) = update.get("@type").and_then(Value::as_str) else {
            return false;
        };

        match kind {
            "updateNewChat" => update
                .get("chat")
                .is_some_and(|chat| self.insert_from_json(chat, users)),
            "updateChatPhoto" => {
                // 群组 / 频道换头像（私聊头像走 updateUser 的 profile_photo）
                let (Some(id), Some(photo)) = (
                    update.get("chat_id").and_then(Value::as_i64),
                    update.get("photo"),
                ) else {
                    return false;
                };
                let photo = photo
                    .is_null()
                    .then_some(None)
                    .unwrap_or_else(|| crate::store::models::AvatarPhoto::from_json(photo, 160));
                let Some(item) = self.items.get_mut(&id) else {
                    return false;
                };
                item.photo = photo;
                self.bump();
                true
            }
            // 管理员改了群 / 频道的默认成员权限：`chat.permissions` 整块换新，
            // 资料页「编辑群信息」入口（ProfileData::can_edit_chat_info 的 Member 分支）
            // 读的就是这一位，不刷新会一直停在旧权限上。
            "updateChatPermissions" => {
                let (Some(id), Some(permissions)) = (
                    update.get("chat_id").and_then(Value::as_i64),
                    update.get("permissions"),
                ) else {
                    return false;
                };
                let can_change_info = permissions
                    .get("can_change_info")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.with(id, |item| item.can_change_info = can_change_info);
                true
            }
            // 屏蔽 / 解除屏蔽：私聊 / 机器人的底栏按这个标记切「取消屏蔽」胶囊，
            // 不处理会一直停在旧状态（TDLib 只在列表更新时带 chat.block_list）。
            "updateChatBlockList" => {
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                let blocked = crate::store::models::block_list_is_main(update.get("block_list"));
                self.with(id, |item| item.blocked = blocked);
                true
            }
            // 陌生人操作栏 / 账号信息卡：TDLib 在添加联系人、屏蔽、关闭或对方状态变化后
            // 通过这条 update 替换或清空 `chat.action_bar`；不接会让栏一直停在旧状态。
            "updateChatActionBar" => {
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                let action_bar =
                    crate::store::models::ChatActionBarInfo::from_json(update.get("action_bar"));
                self.with(id, |item| item.action_bar = action_bar);
                true
            }
            // 会话背景变了（设置 / 移除 / 对方改了）：
            // 「为此聊天设置了新壁纸」卡片按钮的「查看壁纸 / 移除」判定读的就是这个 id。
            // 不处理的话，移除成功后按钮会一直停在「移除」——因为 UI 只认这个缓存。
            // `background` 为 null = 恢复默认背景，id 归 0。
            "updateChatBackground" => {
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                let background_id = update
                    .pointer("/background/background/id")
                    .and_then(crate::store::models::int_of)
                    .unwrap_or(0);
                self.with(id, |item| item.background_id = background_id);
                true
            }
            "updateChatTitle" => {
                let (Some(id), Some(title)) = (
                    update.get("chat_id").and_then(Value::as_i64),
                    update.get("title").and_then(Value::as_str),
                ) else {
                    return false;
                };
                self.with(id, |item| {
                    // 收藏夹标题是客户端本地化结果，TDLib 推来的标题是自己的名字：
                    // 不能让它覆盖掉「收藏夹」。
                    if item.kind == ChatKind::Saved {
                        item.title = crate::i18n::tr("SavedMessages", "我的收藏");
                    } else {
                        item.title = title.to_owned();
                    }
                });
                self.refresh_service_preview(id);
                self.refresh_sender_chat_dependents(id);
                true
            }
            "updateChatLastMessage" => {
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                let last = update.get("last_message");
                let content = last.and_then(|message| message.get("content"));
                let preview = content
                    .map(super::models::chat_preview_parts)
                    .unwrap_or_default();
                let message_id = last
                    .and_then(|message| message.get("id"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let date = last
                    .and_then(|message| message.get("date"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let outgoing = last
                    .and_then(|message| message.get("is_outgoing"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let sender_id = last
                    .and_then(|message| message.pointer("/sender_id/user_id"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let sender_chat_id = last
                    .and_then(|message| message.pointer("/sender_id/chat_id"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let sender = if outgoing {
                    None
                } else if sender_chat_id != 0 {
                    if sender_chat_id == id {
                        None
                    } else {
                        self.items
                            .get(&sender_chat_id)
                            .map(|chat| chat.title.clone())
                            .filter(|title| !title.trim().is_empty())
                    }
                } else {
                    users.get(&sender_id).map(UserInfo::display)
                };
                let service = content.and_then(super::message::service_msg_from_json);
                // `positions` 是会话在各 list 的完整位置；每个 list 的 order 独立编号。
                // 主列表只能读 chatListMain，绝不能取所有位置的最大值 —— 否则文件夹 /
                // 归档的 order 会把会话顶到主列表前面（list 分别排序）。
                let positions = update.get("positions").and_then(Value::as_array);
                let main_position = positions.and_then(|positions| {
                    positions.iter().find(|position| {
                        position.pointer("/list/@type").and_then(Value::as_str)
                            == Some("chatListMain")
                    })
                });
                let archive_position = positions.and_then(|positions| {
                    positions.iter().find(|position| {
                        position.pointer("/list/@type").and_then(Value::as_str)
                            == Some("chatListArchive")
                    })
                });
                let has_positions = positions.is_some_and(|positions| !positions.is_empty());
                let (has_position_source, is_public_service_announcement, is_mtproto_proxy) =
                    super::models::chat_source_flags(update);
                let main_order = main_position.and_then(|p| super::models::int_field(p, "order"));
                let archive_order =
                    archive_position.and_then(|p| super::models::int_field(p, "order"));
                let order = main_order.or(archive_order).unwrap_or(0);
                let pinned = main_position
                    .or(archive_position)
                    .and_then(|position| position.get("is_pinned"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let archived = main_position.is_none() && archive_position.is_some();
                // `positions` 是会话在所有 list 的完整快照：聊天文件夹各自的
                // order / is_pinned 必须一起更新，否则分组列表只知道旧顺序，
                // 新消息不会把会话顶到分组前面、分组置顶也会丢图钉。
                let folder_updates: Vec<(i32, i64, bool)> = positions
                    .into_iter()
                    .flatten()
                    .filter_map(|position| {
                        if position.pointer("/list/@type").and_then(Value::as_str)
                            != Some("chatListFolder")
                        {
                            return None;
                        }
                        let folder_id = super::models::int_at(position, "/list/chat_folder_id")
                            .unwrap_or(0) as i32;
                        if folder_id == 0 {
                            return None;
                        }
                        let order = super::models::int_field(position, "order").unwrap_or(0);
                        let pinned = position
                            .get("is_pinned")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        Some((folder_id, order, pinned))
                    })
                    .collect();
                self.with(id, |item| {
                    item.last_message = preview.text;
                    item.last_message_id = message_id;
                    item.last_message_date = date;
                    item.last_sender_id = sender_id;
                    item.last_sender_chat_id = sender_chat_id;
                    item.last_service_member_names = content
                        .map(|content| super::message::service_member_names(content, users))
                        .unwrap_or_default();
                    item.last_service = service;
                    item.outgoing = outgoing;
                    item.sender = sender;
                    item.sender_photo = users.get(&sender_id).and_then(|user| user.photo.clone());
                    item.sender_accent = users.get(&sender_id).map(|user| user.accent);
                    item.last_media_thumb = preview.thumb;
                    item.last_media_spoiler = preview.media_spoiler;
                    item.last_text_spoilers = preview.text_spoilers;
                    item.media = preview.media;
                    item.time_text.clear();
                    for (folder_id, folder_order, folder_pinned) in folder_updates {
                        item.set_folder_position(folder_id, folder_order, folder_pinned);
                    }
                    if has_positions {
                        // `positions` 是完整快照：没有 chatListMain 项就说明会话不在
                        // 主列表里（只归档 / 只在分组 / 已从列表移除），「全部对话」
                        // 不能把它算进来。
                        item.in_main = main_position
                            .and_then(|position| super::models::int_field(position, "order"))
                            .is_some_and(|order| order != 0);
                        // 只有主列表 / 归档位置存在时才改主列表排序：位置快照里
                        // 可能只有文件夹位置，这时主列表的 order 不能被清零。
                        if main_position.is_some() || archive_position.is_some() {
                            item.order = order;
                            item.pinned = pinned;
                            item.archived = archived;
                        } else {
                            // 快照里既没有主列表也没有归档：会话不在任何列表里，
                            // 从主列表索引摘掉，别让它靠旧 order 留在列表/未读里。
                            item.order = 0;
                            item.archived = false;
                        }
                        item.has_position_source = has_position_source;
                        item.is_public_service_announcement = is_public_service_announcement;
                        item.is_mtproto_proxy = is_mtproto_proxy;
                    }
                });
                self.index_sender(id);
                self.refresh_service_preview(id);
                true
            }
            "updateChatViewAsTopics" => {
                let (Some(id), Some(view)) = (
                    update.get("chat_id").and_then(Value::as_i64),
                    update.get("view_as_topics").and_then(Value::as_bool),
                ) else {
                    return false;
                };
                self.set_view_as_topics(id, view);
                true
            }
            "updateChatIsMarkedAsUnread" => {
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                let marked = update
                    .get("is_marked_as_unread")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.with(id, |item| item.marked_as_unread = marked);
                true
            }
            "updateChatUnreadCount" | "updateChatReadInbox" => {
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                // updateChatUnreadCount 只改计数，不能清除或伪造云端边界。
                if kind == "updateChatReadInbox" {
                    if let Some(message_id) =
                        super::models::int_field(update, "last_read_inbox_message_id")
                    {
                        self.last_read_inbox_message_ids.insert(id, message_id);
                    }
                }
                let unread = update
                    .get("unread_count")
                    .and_then(Value::as_i64)
                    .unwrap_or(0) as i32;
                self.with(id, |item| item.unread = unread);
                true
            }
            "updateChatReadOutbox" => {
                // 对方读到我发的第几条：消息行的双勾（`MessageView.read`）按它刷新。
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                let Some(message_id) =
                    super::models::int_field(update, "last_read_outbox_message_id")
                else {
                    return false;
                };
                self.last_read_outbox_message_ids.insert(id, message_id);
                true
            }
            "updateChatOrder" => {
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                let order = super::models::int_field(update, "order").unwrap_or(0);
                self.with(id, |item| item.order = order);
                true
            }
            "updateChatPosition" => {
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                let Some(position) = update.get("position") else {
                    return false;
                };
                let list = position
                    .pointer("/list/@type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let order = super::models::int_field(position, "order").unwrap_or(0);
                let pinned = position
                    .get("is_pinned")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let folder_id =
                    super::models::int_at(position, "/list/chat_folder_id").unwrap_or(0) as i32;
                let source = position.get("source").filter(|source| !source.is_null());
                let source_type = source
                    .and_then(|source| source.pointer("/@type"))
                    .and_then(Value::as_str);
                let flags = PositionSourceFlags {
                    has_source: source.is_some(),
                    is_public_service_announcement: source_type
                        == Some("chatSourcePublicServiceAnnouncement"),
                    is_mtproto_proxy: source_type == Some("chatSourceMtprotoProxy"),
                };
                self.with(id, |item| {
                    apply_list_position(item, list, folder_id, order, pinned, flags)
                });
                true
            }
            "updateChatMessageSender" => {
                // 发送身份切换（含用户在其它客户端切了）：`message_sender_id` 为 null 表示
                // 当前聊天不支持切换发送身份。
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                let sender = update
                    .get("message_sender_id")
                    .filter(|value| !value.is_null())
                    .and_then(MessageSenderId::from_json);
                self.with(id, |item| item.message_sender_id = sender);
                true
            }
            "updateChatNotificationSettings" => {
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                let muted = update
                    .pointer("/notification_settings/mute_for")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    > 0;
                self.with(id, |item| item.muted = muted);
                true
            }
            _ => false,
        }
    }

    /// `updateNewChat` 到达时，如果 users 表里已经有对方/发送者信息就顺手补上。
    fn apply_user_to(&mut self, chat_id: i64, users: &HashMap<i64, UserInfo>) {
        let Some(item) = self.items.get(&chat_id) else {
            return;
        };
        let user_id = item.user_id;
        let sender_id = item.last_sender_id;
        let sender_chat_id = item.last_sender_chat_id;
        if let Some(user) = user_id.and_then(|id| users.get(&id)) {
            let online = user.online;
            let status = user.status_text(crate::store::models::unix_now());
            let name = user.display();
            let deleted = user.deleted;
            let is_bot = user.is_bot;
            if let Some(item) = self.items.get_mut(&chat_id) {
                item.online = online;
                item.status_text = status;
                item.deleted = deleted;
                if deleted || item.title.is_empty() {
                    item.title = name;
                }
                // 新建会话时就带上 user 的话顺便纠正 bot 种类
                // （`chatTypePrivate` 分不出普通用户和机器人）。
                if let Some(kind) = match (item.kind, is_bot) {
                    (ChatKind::Private, true) => Some(ChatKind::Bot),
                    (ChatKind::Bot, false) => Some(ChatKind::Private),
                    _ => None,
                } {
                    item.kind = kind;
                }
            }
        }
        if let Some(user) = users.get(&sender_id) {
            let name = user.display();
            let accent = user.accent;
            let photo = user.photo.clone();
            if let Some(item) = self.items.get_mut(&chat_id) {
                if !item.outgoing {
                    item.sender = Some(name);
                }
                item.sender_photo = photo;
                item.sender_accent = Some(accent);
            }
        }
        // 被加成员的名字可能晚于 last_message 到达（getUser / updateUser 滞后）：
        // 这里每次补发送者资料时也刷新成员名缓存，列表预览才不会一直是「某位成员」。
        if let Some(item) = self.items.get_mut(&chat_id) {
            if let Some(service) = item.last_service.as_ref() {
                item.last_service_member_names =
                    super::message::service_member_names(&service.data, users);
            }
        }
        self.refresh_sender_chat(chat_id, sender_chat_id);
        self.refresh_service_preview(chat_id);
    }

    fn with(&mut self, id: i64, f: impl FnOnce(&mut ChatItem)) {
        let item = self.items.entry(id).or_insert_with(|| ChatItem {
            id,
            ..Default::default()
        });
        f(item);
        // 任何字段写入都可能改 order / 归档状态：同步索引 + 让过滤缓存失效。
        self.reindex(id);
        self.bump();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::models::{FolderPosition, SecretChatInfo, SecretChatState};
    use serde_json::json;

    fn new_chat() -> Value {
        json!({
            "@type": "updateNewChat",
            "chat": {
                "id": 100,
                "title": "Alice",
                "unread_count": 0,
                "positions": [
                    { "list": { "@type": "chatListMain" }, "order": 50, "is_pinned": false }
                ],
                "type": { "@type": "chatTypePrivate", "user_id": 7 },
                "last_message": {
                    "date": 1_700_000_000,
                    "is_outgoing": false,
                    "sender_id": { "@type": "messageSenderUser", "user_id": 7 },
                    "content": {
                        "@type": "messageText",
                        "text": { "@type": "formattedText", "text": "hi", "entities": [] }
                    }
                }
            }
        })
    }

    #[test]
    fn applies_chat_and_user_updates() {
        let mut store = ChatStore::new();
        assert!(store.apply(&new_chat(), &HashMap::new()));
        let item = store.get(100).expect("chat");
        assert_eq!(item.order, 50);
        assert_eq!(item.user_id, Some(7));
        assert_eq!(item.last_message_date, 1_700_000_000);

        let user = UserInfo::from_json(&json!({
            "id": 7,
            "first_name": "Alice",
            "status": { "@type": "userStatusOnline" }
        }))
        .expect("user");
        store.apply_user(&user);
        let item = store.get(100).expect("chat");
        assert!(item.online);
        assert_eq!(item.status_text, crate::i18n::tr("Online", "在线"));
    }

    #[test]
    fn update_chat_block_list_tracks_main_list() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        assert!(!store.get(100).expect("chat").blocked);

        let block = json!({
            "@type": "updateChatBlockList",
            "chat_id": 100,
            "block_list": { "@type": "blockListMain" }
        });
        assert!(store.apply(&block, &HashMap::new()));
        assert!(store.get(100).expect("chat").blocked);

        // 只屏蔽动态不算屏蔽会话。
        let stories = json!({
            "@type": "updateChatBlockList",
            "chat_id": 100,
            "block_list": { "@type": "blockListStories" }
        });
        assert!(store.apply(&stories, &HashMap::new()));
        assert!(!store.get(100).expect("chat").blocked);

        let unblock = json!({
            "@type": "updateChatBlockList",
            "chat_id": 100,
            "block_list": null
        });
        assert!(store.apply(&unblock, &HashMap::new()));
        assert!(!store.get(100).expect("chat").blocked);
    }

    /// `updateChatActionBar` 必须替换 / 清空当前会话的操作栏（陌生人文案随它显隐）。
    #[test]
    fn update_chat_action_bar_replaces_and_clears() {
        use crate::store::models::ChatActionBarInfo;
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        assert_eq!(
            store.get(100).expect("chat").action_bar,
            ChatActionBarInfo::None
        );

        let set = json!({
            "@type": "updateChatActionBar",
            "chat_id": 100,
            "action_bar": {
                "@type": "chatActionBarReportAddBlock",
                "can_unarchive": false,
                "account_info": {
                    "registration_month": 8,
                    "registration_year": 2025,
                    "phone_number_country_code": "US"
                }
            }
        });
        assert!(store.apply(&set, &HashMap::new()));
        assert!(matches!(
            store.get(100).expect("chat").action_bar,
            ChatActionBarInfo::ReportAddBlock { .. }
        ));

        let clear = json!({
            "@type": "updateChatActionBar",
            "chat_id": 100,
            "action_bar": null
        });
        assert!(store.apply(&clear, &HashMap::new()));
        assert_eq!(
            store.get(100).expect("chat").action_bar,
            ChatActionBarInfo::None
        );
    }

    #[test]
    fn update_last_message_carries_preview_thumbnail_and_spoiler() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        let update = json!({
            "@type": "updateChatLastMessage",
            "chat_id": 100,
            "last_message": {
                "id": 91,
                "date": 1_700_000_100,
                "is_outgoing": false,
                "content": {
                    "@type": "messageVideo",
                    "has_spoiler": true,
                    "caption": {
                        "@type": "formattedText",
                        "text": "隐藏视频",
                        "entities": [{
                            "offset": 0,
                            "length": 2,
                            "type": { "@type": "textEntityTypeSpoiler" }
                        }]
                    },
                    "video": {
                        "@type": "video",
                        "minithumbnail": {
                            "@type": "minithumbnail",
                            "data": "AQID"
                        },
                        "thumbnail": {
                            "@type": "thumbnail",
                            "file": { "@type": "file", "id": 88, "size": 10 }
                        }
                    }
                }
            },
            "positions": [{
                "list": { "@type": "chatListMain" },
                "order": 60,
                "is_pinned": false
            }]
        });
        assert!(store.apply(&update, &HashMap::new()));
        let item = store.get(100).expect("chat");
        assert_eq!(item.last_message, "隐藏视频");
        assert_eq!(item.media, Some(crate::store::models::MediaKind::Video));
        assert!(item.last_media_spoiler);
        assert_eq!(
            item.last_media_thumb.as_ref().map(|photo| photo.file_id),
            Some(88)
        );
        assert_eq!(item.last_text_spoilers, vec![(0, 6)]);
    }

    #[test]
    fn chat_for_user_skips_temporary_search_rows() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        assert_eq!(store.chat_for_user(7).map(|item| item.id), Some(100));

        // 全局搜索的用户行是临时负 id：同一个 user_id 不能把右击菜单指向它。
        let mut temporary = ChatItem::default();
        temporary.id = -7;
        temporary.user_id = Some(7);
        store.insert(temporary);
        assert_eq!(store.chat_for_user(7).map(|item| item.id), Some(100));
        assert!(store.chat_for_user(8).is_none());
    }

    #[test]
    fn chat_folder_positions_update_membership_without_touching_order() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        let add = json!({
            "@type": "updateChatPosition",
            "chat_id": 100,
            "position": {
                "list": { "@type": "chatListFolder", "chat_folder_id": 9 },
                "order": 42,
                "is_pinned": false
            }
        });
        assert!(store.apply(&add, &HashMap::new()));
        let item = store.get(100).expect("chat");
        // 主列表排序值不能被文件夹 list 的 order 覆盖，否则会话顺序会错乱。
        assert_eq!(item.order, 50);
        assert_eq!(item.folder_ids, vec![9]);
        // 文件夹 list 自己的位置要留下来，分组列表按它排序。
        assert_eq!(
            item.folder_position(9),
            Some(FolderPosition {
                folder_id: 9,
                order: 42,
                pinned: false
            })
        );
        assert!(!item.pinned);

        let remove = json!({
            "@type": "updateChatPosition",
            "chat_id": 100,
            "position": {
                "list": { "@type": "chatListFolder", "chat_folder_id": 9 },
                "order": 0,
                "is_pinned": false
            }
        });
        store.apply(&remove, &HashMap::new());
        assert!(store.get(100).expect("chat").folder_ids.is_empty());
        assert!(store.get(100).expect("chat").folder_position(9).is_none());
        assert_eq!(store.get(100).expect("chat").order, 50);
    }

    /// 分组列表按各 list 自己的 order 排序、分组置顶排最前，且不影响主列表顺序。
    #[test]
    fn folder_list_uses_its_own_positions() {
        let mut store = ChatStore::new();
        let mut items = Vec::new();
        for (id, main_order, folder_order, folder_pinned) in
            [(1, 90, 10, false), (2, 80, 30, false), (3, 70, 5, true)]
        {
            let mut item = ChatItem {
                id,
                title: format!("chat {id}"),
                order: main_order,
                folder_ids: vec![7],
                last_message_date: 1_700_000_000 - id,
                ..Default::default()
            };
            item.set_folder_position(7, folder_order, folder_pinned);
            items.push(item);
        }
        for item in items {
            store.insert(item);
        }
        // 主列表仍按主列表 order：1 → 2 → 3。
        assert_eq!(
            store
                .sorted()
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        // 分组按分组 order：置顶的 3 先，再 2（30）→ 1（10）。
        assert_eq!(store.folder_ordered_ids(7), vec![3, 2, 1]);
        // 主列表 order / 置顶没被分组位置改写。
        assert!(!store.get(1).expect("chat 1").pinned);
        assert!(!store.get(3).expect("chat 3").pinned);
        assert_eq!(store.get(3).expect("chat 3").order, 70);
    }

    /// 归档 / 主列表切换的两条 update 到达顺序不固定，置顶图标不能被清掉。
    #[test]
    fn archive_transition_keeps_pin_whichever_arrives_last() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        let pinned_position = |list: &str, order: i64, pinned: bool| {
            json!({
                "@type": "updateChatPosition",
                "chat_id": 100,
                "position": {
                    "list": { "@type": list },
                    "order": order,
                    "is_pinned": pinned
                }
            })
        };

        // 归档：归档位置先到（置顶），主列表清空位置后到。
        store.apply(
            &pinned_position("chatListArchive", 20, true),
            &HashMap::new(),
        );
        store.apply(&pinned_position("chatListMain", 0, false), &HashMap::new());
        let item = store.get(100).expect("chat");
        assert!(item.archived);
        assert_eq!(item.order, 20, "归档位置不能被主列表的清空事件覆盖");
        assert!(item.pinned, "归档位置的置顶不能被主列表的清空事件清掉");

        // 回到主列表：主列表位置先到（置顶），归档清空位置后到。
        store.apply(&pinned_position("chatListMain", 70, true), &HashMap::new());
        store.apply(
            &pinned_position("chatListArchive", 0, false),
            &HashMap::new(),
        );
        let item = store.get(100).expect("chat");
        assert!(!item.archived);
        assert_eq!(item.order, 70);
        assert!(item.pinned, "离开归档不能把主列表的置顶清掉");
    }

    /// `updateChatReadOutbox`：对方读到第几条要能查到（消息行双勾的数据源）。
    ///
    /// `is_read` 字段——而 TDlib 的 message 构造器里没有这个字段，双勾永远画不出来。
    #[test]
    fn read_outbox_boundary_tracks_update() {
        let users = HashMap::new();
        let mut store = ChatStore::default();
        store.insert_from_json(
            &json!({
                "@type": "chat",
                "id": 100,
                "title": "Alice",
                "type": { "@type": "chatTypePrivate", "user_id": 7 },
                "last_read_outbox_message_id": 12,
                "positions": []
            }),
            &users,
        );
        assert_eq!(
            store.last_read_outbox_message_id(100),
            Some(12),
            "会话快照里的发件箱已读边界要收进状态"
        );

        assert!(store.apply(
            &json!({
                "@type": "updateChatReadOutbox",
                "chat_id": 100,
                "last_read_outbox_message_id": 40
            }),
            &users
        ));
        assert_eq!(store.last_read_outbox_message_id(100), Some(40));

        // 其它会话的边界互不影响。
        assert_eq!(store.last_read_outbox_message_id(200), None);
    }

    /// updateChatLastMessage 的 positions 快照也要同步各分组的 order / 置顶。
    #[test]
    fn last_message_updates_folder_positions() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        store.apply(
            &json!({
                "@type": "updateChatLastMessage",
                "chat_id": 100,
                "positions": [
                    {
                        "list": { "@type": "chatListMain" },
                        "order": 60,
                        "is_pinned": true
                    },
                    {
                        "list": { "@type": "chatListFolder", "chat_folder_id": 9 },
                        "order": 999,
                        "is_pinned": true
                    }
                ],
                "last_message": { "id": 9, "date": 1_700_000_009, "is_outgoing": false }
            }),
            &HashMap::new(),
        );
        let item = store.get(100).expect("chat");
        assert_eq!(item.order, 60);
        assert!(item.pinned);
        assert_eq!(item.folder_ids, vec![9]);
        assert_eq!(
            item.folder_position(9),
            Some(FolderPosition {
                folder_id: 9,
                order: 999,
                pinned: true
            })
        );
        assert!(item.is_pinned_in_folder(9));
    }

    #[test]
    fn moves_chat_between_archive_and_main() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        assert_eq!(store.archived_count(), 0);

        store.apply(
            &json!({
                "@type": "updateChatPosition",
                "chat_id": 100,
                "position": {
                    "list": { "@type": "chatListArchive" },
                    "order": 20,
                    "is_pinned": false
                }
            }),
            &HashMap::new(),
        );
        assert_eq!(store.archived_count(), 1);
        assert_eq!(store.archived()[0].id, 100);

        store.apply(
            &json!({
                "@type": "updateChatPosition",
                "chat_id": 100,
                "position": {
                    "list": { "@type": "chatListMain" },
                    "order": 60,
                    "is_pinned": true
                }
            }),
            &HashMap::new(),
        );
        assert_eq!(store.archived_count(), 0);
        let item = store.get(100).expect("chat");
        assert_eq!(item.order, 60);
        assert!(item.pinned);
    }

    fn position(list: &str, order: i64) -> Value {
        json!({
            "@type": "updateChatPosition",
            "chat_id": 100,
            "position": { "list": { "@type": list }, "order": order, "is_pinned": false }
        })
    }

    #[test]
    fn archive_transition_keeps_the_main_order_whichever_arrives_last() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        assert_eq!(store.get(100).expect("chat").order, 50);

        // 归档：主列表 order=0、归档 order=20
        store.apply(&position("chatListMain", 0), &HashMap::new());
        store.apply(&position("chatListArchive", 20), &HashMap::new());
        let item = store.get(100).expect("chat");
        assert!(item.archived);
        assert_eq!(item.order, 20);

        // 回到主列表，归档那条后到：不能把主列表的 order 清掉
        store.apply(&position("chatListMain", 70), &HashMap::new());
        store.apply(&position("chatListArchive", 0), &HashMap::new());
        let item = store.get(100).expect("chat");
        assert!(!item.archived, "离开归档列表后不能还挂着归档标记");
        assert_eq!(item.order, 70, "归档离开事件不能覆盖主列表的排序值");
        assert!(store.ordered_ids().contains(&100));
    }

    #[test]
    fn sorted_cache_tracks_later_order_changes() {
        let mut store = ChatStore::new();
        let mut older = ChatItem {
            id: 1,
            title: "older".to_owned(),
            ..Default::default()
        };
        older.order = 10;
        let mut newer = ChatItem {
            id: 2,
            title: "newer".to_owned(),
            ..Default::default()
        };
        newer.order = 20;
        store.insert(older);
        store.insert(newer);
        assert_eq!(
            store.sorted().iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![2, 1]
        );

        // 排序缓存必须跟着 update 失效：会话 1 被顶到最前。
        store.apply(
            &json!({ "@type": "updateChatOrder", "chat_id": 1, "order": 30 }),
            &HashMap::new(),
        );
        assert_eq!(
            store.sorted().iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![1, 2]
        );
    }

    /// 示例夹具的 order 必须保持 TDLib 的置顶不变式：置顶会话的 order 全部大于未置顶。
    ///
    /// `ordered_ids` 只按 order 倒序（真实 TDLib 保证置顶会话拿更大的 order）；
    /// 话题演示会话的 order 必须低于置顶会话，保证 demo 列表的置顶行留在顶部。
    #[test]
    fn demo_fixture_orders_keep_pinned_chats_on_top() {
        let mut store = ChatStore::new();
        let mut items = crate::store::mock::mock_chats();
        items.extend(crate::store::mock_topics::demo_topic_chats());
        for item in items {
            store.insert(item);
        }
        let mut unpinned_seen = false;
        for item in store.sorted() {
            if item.pinned {
                assert!(
                    !unpinned_seen,
                    "置顶会话 {} 排在未置顶会话之后：示例夹具的 order 破了 TDLib 的不变式",
                    item.id
                );
            } else {
                unpinned_seen = true;
            }
        }
    }

    #[test]
    fn last_message_uses_main_order_not_folder_order() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        store.apply(
            &json!({
                "@type": "updateChatLastMessage",
                "chat_id": 100,
                "positions": [
                    {
                        "list": { "@type": "chatListMain" },
                        "order": 60,
                        "is_pinned": false
                    },
                    {
                        "list": { "@type": "chatListFolder", "chat_folder_id": 9 },
                        "order": 999,
                        "is_pinned": true
                    }
                ],
                "last_message": {
                    "date": 1_700_000_001,
                    "is_outgoing": false,
                    "content": {
                        "@type": "messageText",
                        "text": { "@type": "formattedText", "text": "new", "entities": [] }
                    }
                }
            }),
            &HashMap::new(),
        );
        let item = store.get(100).expect("chat");
        // 文件夹 order 999 不能污染主列表；主列表仍按 60 排序。
        assert_eq!(item.order, 60);
        assert!(!item.pinned);
        assert!(!item.archived);
    }

    /// 页内序号只做兜底：TDLib 的真实位置（真实段 ≈ date*2^32、置顶段更高）
    /// 不能被覆盖，否则置顶会话会被压到页内位置、最近更新的会话全被顶到最上面。
    #[test]
    fn list_order_keeps_real_positions_and_fills_unknown_ones() {
        let mut store = ChatStore::new();
        store.insert(ChatItem {
            id: 1,
            title: "pinned".to_owned(),
            order: 9_221_294_784_512_000_016,
            pinned: true,
            last_message_date: 1_796_000_000,
            ..Default::default()
        });
        store.insert(ChatItem {
            id: 2,
            title: "positioned".to_owned(),
            order: 7_714_306_213_361_722_941,
            last_message_date: 1_796_126_881,
            ..Default::default()
        });
        // 冷启动没有任何位置信息，只有最后消息时间。
        store.insert(ChatItem {
            id: 3,
            title: "no position".to_owned(),
            last_message_date: 1_796_100_000,
            ..Default::default()
        });

        store.apply_list_order(&[3, 2, 1], false);

        assert_eq!(
            store.get(2).expect("positioned").order,
            7_714_306_213_361_722_941,
            "真实位置不能被页内序号覆盖"
        );
        assert_eq!(
            store.get(2).expect("positioned").pinned,
            false,
            "置顶状态与 order 都不该被页序号改写"
        );
        assert_eq!(
            store.get(3).expect("no position").order,
            1_796_100_000 * (1i64 << 32),
            "没有位置时用 date*2^32 的同尺度兜底值"
        );
        // 置顶在最前，其后按时间：2（1_796_126_881）→ 3（1_796_100_000）。
        assert_eq!(store.ordered_ids(), vec![1, 2, 3]);
    }

    /// 不在 chatListMain 里的会话不能被兜底逻辑塞回「全部对话」：
    /// 成员只看 `getChats` 页 / `positions` 的 list 类型，页外且没位置的会话
    /// （已从列表删除、只存在于本地库）不参与主列表排序，也不算进未读。
    #[test]
    fn list_order_does_not_resurrect_chats_outside_the_list() {
        let mut store = ChatStore::new();
        store.insert(ChatItem {
            id: 1,
            title: "member".to_owned(),
            last_message_date: 1_796_000_000,
            ..Default::default()
        });
        store.insert(ChatItem {
            id: 2,
            title: "not in list".to_owned(),
            last_message_date: 1_795_000_000,
            ..Default::default()
        });

        store.apply_list_order(&[1], false);

        let member = store.get(1).expect("member");
        assert!(member.in_main, "页内成员要进主列表");
        assert!(member.order > 0, "页内成员要拿到兜底排序值");
        let ghost = store.get(2).expect("not in list");
        assert!(!ghost.in_main, "页外会话不属于主列表");
        assert_eq!(ghost.order, 0, "没有位置的会话不能被兜底值塞回列表");
    }

    /// 主列表成员只看 `chatListMain` 位置：只有文件夹 / 归档位置的会话不在
    /// 「全部对话」里，位置清空（order 0）后也要立刻退出。
    #[test]
    fn main_membership_follows_chat_list_positions() {
        let mut store = ChatStore::new();
        store.apply(
            &json!({
                "@type": "updateNewChat",
                "chat": {
                    "id": 200,
                    "title": "folder only",
                    "positions": [{
                        "list": { "@type": "chatListFolder", "chat_folder_id": 4 },
                        "order": 5,
                        "is_pinned": false
                    }],
                    "type": { "@type": "chatTypePrivate", "user_id": 7 },
                    "last_message": { "date": 1_700_000_000, "is_outgoing": false }
                }
            }),
            &HashMap::new(),
        );
        let item = store.get(200).expect("chat");
        assert!(!item.in_main, "只有分组位置的不算主列表");
        assert_eq!(item.order, 0, "没有主列表位置就没有主列表排序值");
        assert_eq!(item.folder_ids, vec![4]);

        store.apply(
            &json!({
                "@type": "updateChatPosition",
                "chat_id": 200,
                "position": { "list": { "@type": "chatListMain" }, "order": 42, "is_pinned": false }
            }),
            &HashMap::new(),
        );
        let item = store.get(200).expect("chat");
        assert!(item.in_main);
        assert_eq!(item.order, 42);

        store.apply(
            &json!({
                "@type": "updateChatPosition",
                "chat_id": 200,
                "position": { "list": { "@type": "chatListMain" }, "order": 0, "is_pinned": false }
            }),
            &HashMap::new(),
        );
        let item = store.get(200).expect("chat");
        assert!(!item.in_main, "离开主列表后不能再算进「全部对话」");
        assert_eq!(item.order, 0);
    }

    /// 页外成员不能被「降级到页下方」：已有的真实位置必须原样保留。
    #[test]
    fn list_order_page_does_not_demote_offscreen_members() {
        let mut store = ChatStore::new();
        store.insert(ChatItem {
            id: 1,
            title: "pinned".to_owned(),
            order: 9_221_294_784_512_000_016,
            pinned: true,
            last_message_date: 1_796_000_000,
            ..Default::default()
        });
        store.insert(ChatItem {
            id: 2,
            title: "page".to_owned(),
            order: 7_714_306_213_361_722_941,
            last_message_date: 1_796_126_881,
            ..Default::default()
        });

        store.apply_list_order(&[2], false);
        assert_eq!(
            store.get(1).expect("pinned").order,
            9_221_294_784_512_000_016,
            "页外成员的真实位置不能被页序号改写"
        );
        assert_eq!(store.ordered_ids(), vec![1, 2]);
    }

    #[test]
    fn fills_group_sender_from_users() {
        let mut store = ChatStore::new();
        let mut users = HashMap::new();
        users.insert(
            7,
            UserInfo {
                id: 7,
                first_name: "Alice".to_owned(),
                ..Default::default()
            },
        );
        store.apply(&new_chat(), &users);
        let item = store.get(100).expect("chat");
        assert_eq!(item.sender.as_deref(), Some("Alice"));
    }

    #[test]
    fn service_last_message_uses_readable_text() {
        let mut store = ChatStore::new();
        let mut users = HashMap::new();
        users.insert(
            8,
            UserInfo {
                id: 8,
                first_name: "Bob".to_owned(),
                ..Default::default()
            },
        );
        store.apply(
            &json!({
                "@type": "updateNewChat",
                "chat": {
                    "id": 200,
                    "title": "Group",
                    "type": { "@type": "chatTypeBasicGroup", "basic_group_id": 2 },
                    "last_message": {
                        "date": 1_700_000_000,
                        "is_outgoing": false,
                        "sender_id": { "@type": "messageSenderUser", "user_id": 8 },
                        "content": {
                            "@type": "messageChatChangeTitle",
                            "title": "Renamed"
                        }
                    }
                }
            }),
            &users,
        );
        let item = store.get(200).expect("chat");
        assert_eq!(item.sender.as_deref(), Some("Bob"));
        assert!(item.last_message.contains("Bob"));
        assert!(!item.last_message.contains("messageChatChangeTitle"));
    }

    #[test]
    fn channel_identity_sender_follows_late_chat_title() {
        let mut store = ChatStore::new();
        store.apply(
            &json!({
                "@type": "updateNewChat",
                "chat": {
                    "id": 200,
                    "title": "Group",
                    "type": { "@type": "chatTypeBasicGroup", "basic_group_id": 2 },
                    "last_message": {
                        "date": 1_700_000_000,
                        "is_outgoing": false,
                        "sender_id": { "@type": "messageSenderChat", "chat_id": 300 },
                        "content": {
                            "@type": "messageText",
                            "text": { "@type": "formattedText", "text": "hi", "entities": [] }
                        }
                    }
                }
            }),
            &HashMap::new(),
        );
        assert!(store.get(200).expect("chat").sender.is_none());

        store.apply(
            &json!({
                "@type": "updateNewChat",
                "chat": {
                    "id": 300,
                    "title": "Channel",
                    "type": { "@type": "chatTypeSupergroup", "supergroup_id": 3, "is_channel": true }
                }
            }),
            &HashMap::new(),
        );
        assert_eq!(
            store.get(200).expect("chat").sender.as_deref(),
            Some("Channel")
        );

        store.apply(
            &json!({
                "@type": "updateChatTitle",
                "chat_id": 300,
                "title": "Renamed Channel"
            }),
            &HashMap::new(),
        );
        assert_eq!(
            store.get(200).expect("chat").sender.as_deref(),
            Some("Renamed Channel")
        );
    }

    #[test]
    fn update_title_goes_through_json_path() {
        let mut store = ChatStore::new();
        assert!(store.apply(
            &json!({
                "@type": "updateChatTitle",
                "chat_id": 100,
                "title": "Typed"
            }),
            &HashMap::new(),
        ));
        assert_eq!(store.get(100).expect("chat").title, "Typed");
    }

    #[test]
    fn update_marked_unread_and_read_inbox_reach_store() {
        let mut store = ChatStore::new();
        assert!(store.apply(
            &json!({
                "@type": "updateChatIsMarkedAsUnread",
                "chat_id": 100,
                "is_marked_as_unread": true
            }),
            &HashMap::new(),
        ));
        assert!(store.get(100).expect("chat").marked_as_unread);

        assert!(store.apply(
            &json!({
                "@type": "updateChatReadInbox",
                "chat_id": 100,
                "last_read_inbox_message_id": 9,
                "unread_count": 3
            }),
            &HashMap::new(),
        ));
        assert_eq!(store.get(100).expect("chat").unread, 3);
    }

    #[test]
    fn inbox_boundary_tracks_snapshots_and_read_updates() {
        let users = HashMap::new();
        let mut store = ChatStore::new();
        assert_eq!(store.last_read_inbox_message_id(100), None);
        let mut update = new_chat();
        update["chat"]["last_read_inbox_message_id"] = json!(0);
        assert!(store.apply(&update, &users));
        assert_eq!(store.last_read_inbox_message_id(100), Some(0));

        let revision = store.revision();
        assert!(store.apply(
            &json!({
                "@type": "updateChatReadInbox", "chat_id": 100,
                "last_read_inbox_message_id": 9, "unread_count": 3
            }),
            &users
        ));
        assert_eq!(store.last_read_inbox_message_id(100), Some(9));
        assert_eq!(store.get(100).unwrap().unread, 3);
        assert_ne!(store.revision(), revision);

        // getChat 与 updateNewChat 共用原始快照入口，支持 TDLib 的字符串 int64。
        update["chat"]["last_read_inbox_message_id"] = json!("9007199254740993");
        assert!(store.insert_from_json(&update["chat"], &users));
        assert_eq!(
            store.last_read_inbox_message_id(100),
            Some(9_007_199_254_740_993)
        );
    }

    #[test]
    fn inbox_boundary_survives_legacy_counts_and_partial_snapshots() {
        let users = HashMap::new();
        let mut store = ChatStore::new();
        // 更新可先于完整会话到达。
        assert!(store.apply(
            &json!({
                "@type": "updateChatReadInbox", "chat_id": 100,
                "last_read_inbox_message_id": "42", "unread_count": 2
            }),
            &users
        ));
        assert!(store.apply(&new_chat(), &users));
        assert!(store.apply(
            &json!({
                "@type": "updateChatUnreadCount", "chat_id": 100,
                "last_read_inbox_message_id": 999, "unread_count": 1
            }),
            &users
        ));
        assert_eq!(store.get(100).unwrap().unread, 1);
        assert_eq!(store.last_read_inbox_message_id(100), Some(42));
        assert!(store.apply(
            &json!({
                "@type": "updateChatReadInbox", "chat_id": 100, "unread_count": 0
            }),
            &users
        ));
        let item = store.get(100).unwrap().clone();
        store.insert_with_users(item.clone(), &users);
        store.insert(item);
        assert_eq!(store.last_read_inbox_message_id(100), Some(42));
    }

    #[test]
    fn inbox_boundary_is_isolated_and_cleared_with_chats() {
        let users = HashMap::new();
        let mut store = ChatStore::new();
        for id in [100, 200] {
            assert!(store.apply(
                &json!({
                    "@type": "updateChatReadInbox", "chat_id": id,
                    "last_read_inbox_message_id": id + 1, "unread_count": 0
                }),
                &users
            ));
        }
        assert!(store.remove(100).is_some());
        assert_eq!(store.last_read_inbox_message_id(100), None);
        assert_eq!(store.last_read_inbox_message_id(200), Some(201));
        assert!(store.apply(&new_chat(), &users));
        assert_eq!(store.last_read_inbox_message_id(100), None);
        store.clear();
        assert_eq!(store.last_read_inbox_message_id(200), None);
    }

    #[test]
    fn update_chat_order_from_old_schema_still_applies() {
        // updateChatOrder 已不在 td_api.tl（旧 TDLib 构造器），JSON 实现照旧处理。
        let mut store = ChatStore::new();
        let mut item = ChatItem {
            id: 1,
            title: "x".to_owned(),
            ..Default::default()
        };
        item.order = 10;
        store.insert(item);
        assert!(store.apply(
            &json!({ "@type": "updateChatOrder", "chat_id": 1, "order": 30 }),
            &HashMap::new(),
        ));
        assert_eq!(store.get(1).expect("chat").order, 30);
    }

    #[test]
    fn only_groups_show_a_sender_prefix() {
        assert!(crate::store::models::ChatKind::Group.shows_sender());
        assert!(!crate::store::models::ChatKind::Private.shows_sender());
        assert!(!crate::store::models::ChatKind::Channel.shows_sender());
        assert!(!crate::store::models::ChatKind::Saved.shows_sender());
    }

    /// 聊天列表预览也要走和消息气泡同一套「超级群自我加入」分支：
    /// `updateChatLastMessage` 里的 messageChatAddMembers（成员 = 发送者 = 当前账号）
    /// 必须显示 `ChannelMegaJoined`，不能是「你 添加了 某位成员」。
    #[test]
    fn list_preview_uses_mega_joined_key_for_supergroup_self_join() {
        let mut store = ChatStore::new();
        let chat = json!({
            "@type": "updateNewChat",
            "chat": {
                "id": 300,
                "title": "12 chat",
                "unread_count": 0,
                "positions": [
                    { "list": { "@type": "chatListMain" }, "order": 50, "is_pinned": false }
                ],
                "type": { "@type": "chatTypeSupergroup", "supergroup_id": 900, "is_channel": false }
            }
        });
        store.apply(&chat, &HashMap::new());
        store.set_self_user(7);
        let update = json!({
            "@type": "updateChatLastMessage",
            "chat_id": 300,
            "last_message": {
                "id": 10,
                "date": 1_700_000_100,
                "is_outgoing": true,
                "sender_id": { "@type": "messageSenderUser", "user_id": 7 },
                "content": {
                    "@type": "messageChatAddMembers",
                    "member_user_ids": [7]
                }
            }
        });
        assert!(store.apply(&update, &HashMap::new()));
        let item = store.get(300).expect("chat");
        assert_eq!(
            item.last_message,
            crate::i18n::lookup_exact("ChannelMegaJoined").expect("应有 ChannelMegaJoined")
        );
    }

    #[test]
    fn getchat_second_insert_with_deep_nested_service_message_does_not_overflow() {
        // 复现：同一个 chat 第一次通过 updateNewChat 解析成功；第二次（模拟 getChat
        // 刷新后走 insert_with_users 覆盖写入同一 id）如果旧 ChatItem 持有很深的
        // last_service.data（嵌套的 forward_info / reply_to 等），HashMap::insert
        // 覆盖旧值触发的递归 Drop 会在当前调用栈上叠加，深嵌套数据可能栈溢出。
        // 这里构造一个几千层嵌套的 Value 模拟最坏情况，验证覆盖写入不会崩。
        fn deep_nested_value(depth: usize) -> Value {
            // 不能用 `json!({ "inner": v })`：v 是已存在的 Value 时，json! 宏会走
            // `serde_json::to_value(&v)`，而 Value 的 Serialize 实现是递归遍历整棵树的，
            // 循环到后期每次都要重新递归序列化一遍已经很深的树，会在“构造测试夹具”
            // 这一步本身就栈溢出，和要验证的生产代码路径（insert/Drop）无关。
            // 这里直接用 serde_json::Map 搭建，只做一次性的 move，不触发递归序列化。
            let mut v = Value::Bool(true);
            for _ in 0..depth {
                let mut map = serde_json::Map::new();
                map.insert("inner".to_owned(), v);
                v = Value::Object(map);
            }
            v
        }

        let mut store = ChatStore::new();
        let make_item = || ChatItem {
            id: 100,
            title: "Deep".to_owned(),
            last_service: Some(crate::store::message::ServiceMsg {
                kind: "messageChatAddMembers".to_owned(),
                text: String::new(),
                data: deep_nested_value(20_000),
                member_names: Vec::new(),
                checklist: None,
            }),
            ..Default::default()
        };

        // 第一次插入（对应updateNewChat）。
        store.insert(make_item());
        assert!(store.get(100).is_some());

        // 第二次插入同一个 id（对应getChat 刷新），旧值被覆盖并释放。
        store.insert_with_users(make_item(), &HashMap::new());
        assert!(store.get(100).is_some());
    }

    #[test]
    fn deleted_private_user_replaces_id_fallback_title() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        store.apply_user(
            &UserInfo::from_json(&json!({
                "id": 7,
                "first_name": "",
                "last_name": "",
                "type": { "@type": "userTypeDeleted" }
            }))
            .expect("user"),
        );
        let item = store.get(100).expect("chat");
        assert!(item.deleted);
        assert_eq!(item.title, crate::i18n::tr("HiddenName", "已注销账户"));
    }

    /// TDLib 的「空用户」（`userTypeUnknown`，除 id 外没有任何资料）必须按已注销账号处理
    /// （td_api.tl：must be handled like a deleted user）：会话行同样打 deleted 标记，
    /// 头像走幽灵图标、标题用「已注销账户」。
    #[test]
    fn empty_user_is_treated_as_deleted() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        store.apply_user(
            &UserInfo::from_json(&json!({
                "id": 7,
                "first_name": "",
                "last_name": "",
                "type": { "@type": "userTypeUnknown" }
            }))
            .expect("user"),
        );
        let item = store.get(100).expect("chat");
        assert!(item.deleted);
        assert_eq!(item.title, crate::i18n::tr("HiddenName", "已注销账户"));
    }

    /// bot 会话同样是 `chatTypePrivate`：收到 user 对象后按 `userTypeBot` 纠正种类，
    /// 资料页才能落到 Bot 分支（否则「打开 Mini App」会被当成非机器人页拒绝）。
    #[test]
    fn bot_user_marks_private_chat_as_bot() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        assert_eq!(store.get(100).expect("chat").kind, ChatKind::Private);
        store.apply_user(
            &UserInfo::from_json(&json!({
                "id": 7,
                "first_name": "示例机器人",
                "type": { "@type": "userTypeBot", "has_main_web_app": true }
            }))
            .expect("user"),
        );
        assert_eq!(store.get(100).expect("chat").kind, ChatKind::Bot);
    }

    /// 会话列表名称后的用户徽标：蓝 V / 机构认证 emoji / Premium / emoji 状态
    /// 全由 user 对象补齐（chat 对象不带用户的这些字段）。
    #[test]
    fn apply_user_fills_list_badges() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(), &HashMap::new());
        let user = UserInfo::from_json(&json!({
            "id": 7,
            "first_name": "Alice",
            "is_premium": true,
            "emoji_status": {
                "@type": "emojiStatus",
                "type": { "@type": "emojiStatusTypeCustomEmoji", "custom_emoji_id": 9001 }
            },
            "verification_status": {
                "is_verified": true,
                "is_scam": false,
                "is_fake": false,
                "bot_verification_icon_custom_emoji_id": 55
            },
            "type": { "@type": "userTypeRegular" }
        }))
        .expect("user");
        store.apply_user(&user);
        let item = store.get(100).expect("chat");
        assert!(item.verified);
        assert_eq!(item.verification_icon, Some(55));
        assert_eq!(item.emoji_status, Some(9001));
        assert!(item.premium);
    }

    /// 超级群信息回填：认证 / 论坛 / 频道私信标（列表徽标 + 话题头像圆角的数据源）。
    #[test]
    fn apply_supergroup_fills_forum_and_direct_badges() {
        let mut store = ChatStore::new();
        let update = json!({
            "@type": "updateNewChat",
            "chat": {
                "id": 200,
                "title": "Channel DMs",
                "positions": [
                    { "list": { "@type": "chatListMain" }, "order": 40, "is_pinned": false }
                ],
                "type": { "@type": "chatTypeSupergroup", "supergroup_id": 500, "is_channel": true },
                "last_message": {
                    "date": 1_700_000_000,
                    "content": {
                        "@type": "messageText",
                        "text": { "@type": "formattedText", "text": "", "entities": [] }
                    }
                }
            }
        });
        store.apply(&update, &HashMap::new());
        let info = SupergroupInfo {
            is_forum: true,
            is_direct_messages_group: true,
            verification: crate::store::models::VerificationStatus {
                is_verified: true,
                ..Default::default()
            },
            ..Default::default()
        };
        store.apply_supergroup(500, &info);
        let item = store.get(200).expect("chat");
        assert!(item.is_forum);
        assert!(item.is_forum_group());
        assert!(item.is_direct_messages_group);
        assert!(item.verified);
    }

    /// chat 对象自带的 emoji 状态（超级群 / 频道）与 `view_as_topics` 话题标记。
    #[test]
    fn chat_emoji_status_and_forum_flag_parse() {
        let chat = json!({
            "id": 9,
            "title": "Channel",
            "type": { "@type": "chatTypeSupergroup", "supergroup_id": 3 },
            "view_as_topics": true,
            "emoji_status": {
                "@type": "emojiStatus",
                "type": { "@type": "emojiStatusTypeUpgradedGift", "model_custom_emoji_id": 77 }
            }
        });
        let item = chat_from_json(&chat).expect("chat");
        assert_eq!(item.emoji_status, Some(77));
        assert!(item.is_forum_group());
    }

    /// `updateSecretChat` 先于会话到达（TDLib 保证）：先按 secret chat id 缓存，
    /// `updateNewChat` 落地时回填到 ChatItem（否则底栏状态条永远不出现）。
    #[test]
    fn secret_chat_state_arrives_before_chat_and_backfills() {
        let mut store = ChatStore::new();
        store.apply_secret_chat(
            777,
            SecretChatInfo {
                state: SecretChatState::Pending,
                is_outbound: true,
            },
        );
        assert!(store.get(4242).is_none(), "会话还没进 store");
        store.apply(
            &json!({
                "@type": "updateNewChat",
                "chat": {
                    "id": 4242,
                    "title": "Secret · 阿哲",
                    "type": { "@type": "chatTypeSecret", "secret_chat_id": 777, "user_id": 42 }
                }
            }),
            &HashMap::new(),
        );
        let item = store.get(4242).expect("secret chat");
        assert_eq!(item.secret_chat_state, SecretChatState::Pending);
        assert!(item.secret_chat_is_outbound);
    }

    /// 会话已在 store 时，后续 `updateSecretChat`（Ready / Closed）当场刷新同一行；
    /// 非秘密聊天不受影响（状态保持未知 = 按可用处理）。
    #[test]
    fn secret_chat_state_updates_existing_row_only() {
        let mut store = ChatStore::new();
        store.apply(
            &json!({
                "@type": "updateNewChat",
                "chat": {
                    "id": 4242,
                    "title": "Secret · 阿哲",
                    "type": { "@type": "chatTypeSecret", "secret_chat_id": 777, "user_id": 42 }
                }
            }),
            &HashMap::new(),
        );
        store.apply_secret_chat(
            777,
            SecretChatInfo {
                state: SecretChatState::Ready,
                is_outbound: false,
            },
        );
        let item = store.get(4242).expect("secret chat");
        assert_eq!(item.secret_chat_state, SecretChatState::Ready);
        assert!(!item.secret_chat_is_outbound);

        store.apply_secret_chat(
            777,
            SecretChatInfo {
                state: SecretChatState::Closed,
                is_outbound: false,
            },
        );
        assert_eq!(
            store.get(4242).expect("secret chat").secret_chat_state,
            SecretChatState::Closed
        );

        store.apply(
            &json!({
                "@type": "updateNewChat",
                "chat": {
                    "id": 100,
                    "title": "Alice",
                    "type": { "@type": "chatTypePrivate", "user_id": 7 }
                }
            }),
            &HashMap::new(),
        );
        store.apply_secret_chat(
            999,
            SecretChatInfo {
                state: SecretChatState::Pending,
                is_outbound: true,
            },
        );
        let private = store.get(100).expect("private chat");
        assert_eq!(private.secret_chat_state, SecretChatState::None);
        assert!(!private.secret_chat_is_outbound);
    }

    /// 会话背景 id 的两个入口：`updateNewChat` 解析与会 `updateChatBackground` 更新。
    ///
    /// `ChatItem.background_id`，不处理这条 update 就永远停在旧值。
    #[test]
    fn chat_background_id_tracks_updates() {
        let mut store = ChatStore::default();
        let users = HashMap::new();
        let mut chat = new_chat();
        chat["chat"]["background"] = json!({
            "@type": "chatBackground",
            "background": { "@type": "background", "id": "7701" },
            "dark_theme_dimming": 0
        });
        assert!(store.apply(&chat, &users));
        assert_eq!(store.get(100).expect("chat").background_id(), 7701);

        // 换成另一张背景。
        assert!(store.apply(
            &json!({
                "@type": "updateChatBackground",
                "chat_id": 100,
                "background": {
                    "@type": "chatBackground",
                    "background": { "@type": "background", "id": "8802" }
                }
            }),
            &users
        ));
        assert_eq!(store.get(100).expect("chat").background_id(), 8802);

        // 恢复默认背景：`background` 为 null → id 归 0（卡片按钮回到「查看壁纸」）。
        assert!(store.apply(
            &json!({
                "@type": "updateChatBackground",
                "chat_id": 100,
                "background": null
            }),
            &users
        ));
        assert_eq!(store.get(100).expect("chat").background_id(), 0);
    }
}
