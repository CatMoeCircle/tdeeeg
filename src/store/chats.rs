//! 会话列表状态机：TDLib `updateChat*` → `ChatItem`。
//!
//! 会话数据集中在一个结构中，按单一更新路径处理，不经过 IPC 中转。

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::Value;

use super::membership::SupergroupInfo;
use super::models::{
    chat_from_json, AvatarAnimation, ChatItem, ChatKind, MessageSenderId, SecretChatInfo, UserInfo,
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
    /// 「archived 且 order != 0」做集合增删，计数 O(1)，判定只看 `item.archived`。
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

/// 把动态头像句柄补到会话已有的静态头像上（不改静态档位 / 本地路径）。
fn set_photo_animation(item: &mut ChatItem, animation: Option<&AvatarAnimation>) -> bool {
    let Some(photo) = item.photo.as_mut() else {
        return false;
    };
    if photo.animation.as_ref() == animation {
        return false;
    }
    photo.animation = animation.cloned();
    if photo.animation.is_some() {
        photo.has_animation = true;
    }
    true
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

    /// 本地乐观更新会话的静音状态；真实结果仍由 TDLib 的
    /// `updateChatNotificationSettings` / `getChat` 回包收敛。
    pub fn set_muted(&mut self, id: i64, muted: bool) {
        self.with(id, |item| item.muted = muted);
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
        // 归档计数增量维护（判定只看 archived）。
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

    /// 按归档排序的会话 id。
    ///
    /// 归档页虚拟化后只需要 id：渲染可见行时再按 id 取引用，滚动时不再整表克隆。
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
                let title = crate::i18n::tr("SavedMessages", "SavedMessages");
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
            let was_deleted = item.deleted;
            if item.deleted != user.deleted {
                item.deleted = user.deleted;
                changed = true;
            }
            // 已注销账户的 TDLib chat.title 是空串；已有数据可能已经写入了「用户 <id>」
            // 兜底，这里必须用 HiddenName 覆盖，不能只在标题为空时更新。占位 user
            // 补全后也要从已注销恢复真实标题。
            if (user.deleted || item.title.is_empty() || (was_deleted && !user.deleted))
                && item.title != display
            {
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
        // 群组预览里的「最后一条发送者」小头像也来自 users 表：用户的动态头像
        // 补到 full info 后要一起刷新，否则列表主头像在动、预览小头像仍是静图。
        let sender_photo = user.photo.clone();
        for id in sender_ids.iter().copied() {
            let Some(item) = self.items.get_mut(&id) else {
                continue;
            };
            if item.last_sender_id == user.id && !item.outgoing {
                if item.sender.as_deref() != Some(display.as_str()) {
                    item.sender = Some(display.clone());
                    changed = true;
                }
                if item.sender_photo.as_ref() != sender_photo.as_ref() {
                    item.sender_photo = sender_photo.clone();
                    changed = true;
                }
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

    /// 插入或覆盖一条会话（示例数据与真实链路共用）。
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

    /// 超级群 full info 带回的动态头像句柄 → 所有指向它的会话行。
    ///
    /// 会话行的 `chat.photo` 是 `chatPhotoInfo`，只有 `has_animation` 布尔；
    /// 视频文件只在 full info 的 `chatPhoto` 里，所以拿到后补到同一张静态头像上。
    pub fn apply_supergroup_animation(
        &mut self,
        supergroup_id: i64,
        animation: Option<AvatarAnimation>,
    ) {
        let mut changed = false;
        for item in self.items.values_mut() {
            if item.supergroup_id == Some(supergroup_id) {
                changed |= set_photo_animation(item, animation.as_ref());
            }
        }
        if changed {
            self.bump();
        }
    }

    /// 普通群 full info 带回的动态头像句柄 → 会话行。
    pub fn apply_basic_group_animation(
        &mut self,
        basic_group_id: i64,
        animation: Option<AvatarAnimation>,
    ) {
        let mut changed = false;
        for item in self.items.values_mut() {
            if item.basic_group_id == Some(basic_group_id) {
                changed |= set_photo_animation(item, animation.as_ref());
            }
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
        item.title = crate::i18n::tr("SavedMessages", "SavedMessages");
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
                let mut photo = photo
                    .is_null()
                    .then_some(None)
                    .unwrap_or_else(|| crate::store::models::AvatarPhoto::from_json(photo, 160));
                let Some(item) = self.items.get_mut(&id) else {
                    return false;
                };
                // 同一张静态头像的重复 update（例如文件下载状态变化）保留已补上的视频句柄；
                // 换了头像则丢掉旧视频，等新 full info 回来再补，绝不能把上一个人的动画
                // 叠到新头像上。
                if let (Some(old), Some(new)) = (item.photo.as_ref(), photo.as_mut()) {
                    new.adopt_animation_from(old);
                }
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
            // 除了「查看壁纸 / 移除」按钮判定的 id，还要保存完整 chatBackground 供聊天区
            // 立即重绘：设置 / 修改 / 恢复默认都要让当前会话的壁纸跟着变。
            // `background` 为 null = 恢复默认背景，id 归 0，聊天区回退全局壁纸。
            "updateChatBackground" => {
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                let background = update
                    .get("background")
                    .filter(|background| !background.is_null())
                    .and_then(
                        crate::store::chat_background::ChatBackgroundView::from_chat_background,
                    );
                let background_id = update
                    .pointer("/background/background/id")
                    .and_then(crate::store::models::int_of)
                    .unwrap_or(0);
                self.with(id, |item| {
                    item.background = background;
                    item.background_id = background_id;
                });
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
                        item.title = crate::i18n::tr("SavedMessages", "SavedMessages");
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
                    item.last_text_custom_emojis = preview.custom_emojis;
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
            "updateChatDraftMessage" => {
                let Some(id) = update.get("chat_id").and_then(Value::as_i64) else {
                    return false;
                };
                let preview = super::draft::draft_text_preview(update.get("draft_message"));
                self.with(id, |item| item.draft = preview);
                // 这条 update 可能代替 updateChatPosition 下发；positions 是会话在各
                // 列表的完整快照。按与 updateChatLastMessage 相同的口径落位。
                let positions = update.get("positions").and_then(Value::as_array);
                let Some(positions) = positions.filter(|positions| !positions.is_empty()) else {
                    return true;
                };
                let main_position = positions.iter().find(|position| {
                    position.pointer("/list/@type").and_then(Value::as_str) == Some("chatListMain")
                });
                let archive_position = positions.iter().find(|position| {
                    position.pointer("/list/@type").and_then(Value::as_str)
                        == Some("chatListArchive")
                });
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
                let folder_updates: Vec<(i32, i64, bool)> = positions
                    .iter()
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
                let (has_position_source, is_public_service_announcement, is_mtproto_proxy) =
                    super::models::chat_source_flags(update);
                self.with(id, |item| {
                    for (folder_id, folder_order, folder_pinned) in folder_updates {
                        item.set_folder_position(folder_id, folder_order, folder_pinned);
                    }
                    item.in_main = main_position
                        .and_then(|position| super::models::int_field(position, "order"))
                        .is_some_and(|order| order != 0);
                    if main_position.is_some() || archive_position.is_some() {
                        item.order = order;
                        item.pinned = pinned;
                        item.archived = archived;
                    } else {
                        item.order = 0;
                        item.archived = false;
                    }
                    item.has_position_source = has_position_source;
                    item.is_public_service_announcement = is_public_service_announcement;
                    item.is_mtproto_proxy = is_mtproto_proxy;
                });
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
            "updateChatUnreadMentionCount" => {
                let (Some(id), Some(count)) = (
                    update.get("chat_id").and_then(super::models::int_of),
                    update
                        .get("unread_mention_count")
                        .and_then(super::models::int_of),
                ) else {
                    return false;
                };
                self.with(id, |item| {
                    item.unread_mention_count = count.clamp(0, i32::MAX as i64) as i32;
                });
                true
            }
            "updateChatUnreadReactionCount" => {
                let (Some(id), Some(count)) = (
                    update.get("chat_id").and_then(super::models::int_of),
                    update
                        .get("unread_reaction_count")
                        .and_then(super::models::int_of),
                ) else {
                    return false;
                };
                self.with(id, |item| {
                    item.unread_reaction_count = count.clamp(0, i32::MAX as i64) as i32;
                });
                true
            }
            "updateMessageMentionRead" => {
                let (Some(id), Some(count)) = (
                    update.get("chat_id").and_then(super::models::int_of),
                    update
                        .get("unread_mention_count")
                        .and_then(super::models::int_of),
                ) else {
                    return false;
                };
                self.with(id, |item| {
                    item.unread_mention_count = count.clamp(0, i32::MAX as i64) as i32;
                });
                true
            }
            "updateMessageUnreadReactions" => {
                let (Some(id), Some(count)) = (
                    update.get("chat_id").and_then(super::models::int_of),
                    update
                        .get("unread_reaction_count")
                        .and_then(super::models::int_of),
                ) else {
                    return false;
                };
                self.with(id, |item| {
                    item.unread_reaction_count = count.clamp(0, i32::MAX as i64) as i32;
                });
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
            "updateChatOnlineMemberCount" => {
                // TDLib 推送的当前在线成员数（0 = 未知）；群 / 频道页头副标题在 > 1 时
                // 追加「, N online」（对齐 Unigram ChatView.Handle）。
                let (Some(id), Some(count)) = (
                    update.get("chat_id").and_then(Value::as_i64),
                    update
                        .get("online_member_count")
                        .and_then(super::models::int_of),
                ) else {
                    return false;
                };
                self.with(id, |item| {
                    item.online_member_count = count.clamp(0, i32::MAX as i64) as i32;
                });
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
mod unread_prompt_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unread_prompt_updates_reach_chat_item() {
        let mut store = ChatStore::new();
        let users = HashMap::new();
        assert!(store.insert_from_json(
            &json!({
                "id": 9,
                "title": "Team",
                "type": {"@type": "chatTypeBasicGroup", "basic_group_id": 7},
                "positions": []
            }),
            &users,
        ));
        assert!(store.apply(
            &json!({
                "@type": "updateChatUnreadMentionCount",
                "chat_id": 9,
                "unread_mention_count": "2"
            }),
            &users,
        ));
        assert!(store.apply(
            &json!({
                "@type": "updateChatUnreadReactionCount",
                "chat_id": 9,
                "unread_reaction_count": 3
            }),
            &users,
        ));
        let item = store.get(9).expect("chat should exist");
        assert_eq!(item.unread_mention_count, 2);
        assert_eq!(item.unread_reaction_count, 3);

        assert!(store.apply(
            &json!({
                "@type": "updateMessageMentionRead",
                "chat_id": 9,
                "message_id": 11,
                "unread_mention_count": 1
            }),
            &users,
        ));
        assert!(store.apply(
            &json!({
                "@type": "updateMessageUnreadReactions",
                "chat_id": 9,
                "message_id": 11,
                "unread_reactions": [],
                "unread_reaction_count": 0
            }),
            &users,
        ));
        let item = store.get(9).expect("chat should exist");
        assert_eq!(item.unread_mention_count, 1);
        assert_eq!(item.unread_reaction_count, 0);
    }
}

#[cfg(test)]
mod subtitle_chat_store_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn online_member_count_update_reaches_chat_item() {
        let mut store = ChatStore::new();
        let users = HashMap::new();
        assert!(store.insert_from_json(
            &json!({
                "id": 9,
                "title": "Team",
                "type": {"@type": "chatTypeSupergroup", "supergroup_id": 7, "is_channel": false},
                "positions": []
            }),
            &users,
        ));
        assert_eq!(store.get(9).unwrap().online_member_count, 0);
        assert!(store.apply(
            &json!({
                "@type": "updateChatOnlineMemberCount",
                "chat_id": 9,
                "online_member_count": 24
            }),
            &users,
        ));
        assert_eq!(store.get(9).unwrap().online_member_count, 24);
        // 0 = 未知：照常覆盖（Unigram > 1 才显示）
        assert!(store.apply(
            &json!({
                "@type": "updateChatOnlineMemberCount",
                "chat_id": 9,
                "online_member_count": 0
            }),
            &users,
        ));
        assert_eq!(store.get(9).unwrap().online_member_count, 0);
    }

    #[test]
    fn apply_user_refreshes_bot_dau_status_text() {
        let mut store = ChatStore::new();
        let users = HashMap::new();
        assert!(store.insert_from_json(
            &json!({
                "id": 10,
                "title": "Agent Bot",
                "type": {"@type": "chatTypePrivate", "user_id": 43},
                "positions": []
            }),
            &users,
        ));
        let bot = UserInfo::from_json(&json!({
            "id": 43,
            "first_name": "Agent Bot",
            "usernames": {"active_usernames": ["helper_agent"]},
            "type": {"@type": "userTypeBot", "active_user_count": 320}
        }))
        .expect("bot should parse");
        store.apply_user(&bot);
        let item = store.get(10).expect("chat should exist");
        assert_eq!(item.kind, ChatKind::Bot);
        assert_eq!(
            item.status_text,
            bot.status_text(crate::store::models::unix_now())
        );
    }

    #[test]
    fn unknown_user_placeholder_waits_for_real_bot_data() {
        let mut store = ChatStore::new();
        let users = HashMap::new();
        assert!(store.insert_from_json(
            &json!({
                "id": 11,
                "title": "Bot",
                "type": {"@type": "chatTypePrivate", "user_id": 44},
                "positions": []
            }),
            &users,
        ));
        let unknown = UserInfo::from_json(&json!({
            "id": 44,
            "first_name": "",
            "status": {"@type": "userStatusEmpty"},
            "type": {"@type": "userTypeUnknown"}
        }))
        .expect("unknown user should parse");
        assert!(unknown.needs_fetch);
        store.apply_user(&unknown);
        let item = store.get(11).expect("chat should exist");
        assert_eq!(item.kind, ChatKind::Private);
        assert_eq!(item.status_text, "");
        assert_eq!(item.title, crate::i18n::tr("HiddenName", "HiddenName"));

        let bot = UserInfo::from_json(&json!({
            "id": 44,
            "first_name": "Bot",
            "status": {"@type": "userStatusOffline", "was_online": 100},
            "type": {"@type": "userTypeBot", "active_user_count": 1200}
        }))
        .expect("bot should parse");
        store.apply_user(&bot);
        let item = store.get(11).expect("chat should exist");
        assert_eq!(item.kind, ChatKind::Bot);
        assert_eq!(item.title, "Bot");
        assert_eq!(
            item.status_text,
            crate::i18n::tr_plural_grouped("BotDAU", "{n} 位月活用户", 1200)
        );
    }

    #[test]
    fn notification_settings_update_and_optimistic_mute_share_state() {
        let mut store = ChatStore::new();
        let users = HashMap::new();
        assert!(store.insert_from_json(
            &json!({
                "id": 12,
                "title": "Channel",
                "type": {"@type": "chatTypeSupergroup", "supergroup_id": 5, "is_channel": true},
                "positions": [],
                "notification_settings": {
                    "mute_for": 3600,
                    "use_default_mute_for": false
                }
            }),
            &users,
        ));
        assert!(store.get(12).expect("chat should exist").muted);

        store.set_muted(12, false);
        assert!(!store.get(12).expect("chat should exist").muted);
        assert!(store.apply(
            &json!({
                "@type": "updateChatNotificationSettings",
                "chat_id": 12,
                "notification_settings": {
                    "mute_for": 0,
                    "use_default_mute_for": false
                }
            }),
            &users,
        ));
        assert!(!store.get(12).expect("chat should exist").muted);
    }
}
