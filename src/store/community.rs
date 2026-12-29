//! 社区（Community）缓存：TDLib 新版 Community API 的瘦身视图。
//!
//! 只缓存**可访问**的社区对象
//! （`updateCommunity` 的 `community.have_access == false` 时从缓存删除），
//! 名称供服务消息 / 入口卡片直接按 id 取用。
//!
//! 缓存做成进程级单例，不把社区字段
//! 塞进 `App`（`app/init.rs` 的构造字面量不归本模块维护）：
//! 数据层（updates）写入、UI 层（资料页入口卡 / 服务消息卡片）只读，
//! 读写都走短临界区的 `RwLock`，不会有跨帧锁。
//!
//! 另外缓存 `getCommunityFullInfo` 的结果（由组件自己持有 ref；
//! 本端需要给入口卡片算「N 个聊天」、给弹窗准备行数据，所以统一放这里）。

use std::collections::{HashMap, HashSet};
use std::sync::{OnceLock, RwLock};

use serde_json::Value;

use super::models::{int_field, AvatarPhoto};

/// 当前用户在社区里的身份（`community.status`）。
///
/// TDLib 没有 `communityMemberStatusRestricted`，这里保留兜底分支。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommunityMemberStatus {
    /// 创建者：拥有全部管理员权限（也是唯一能删除社区的身份）。
    Creator,
    /// 管理员：`can_be_edited` 表示自己能否调整该管理员权限（对当前用户自己的身份无意义，
    /// 但服务端会回填，保留以便未来成员管理页使用）。
    Administrator {
        can_be_edited: bool,
        /// `communityAdministratorRights.can_ban_members`：能否封禁 / 解封社区成员。
        can_ban_members: bool,
        /// `communityAdministratorRights.can_edit_chat_list`：能否增删社区聊天。
        /// 封禁拥有社区聊天的成员时，TDLib 同时要求这一位。
        can_edit_chat_list: bool,
    },
    /// 普通成员。
    Member,
    /// 受限成员（本端目前不会收到，兜底）。
    Restricted,
    /// 被封禁。
    Banned,
    /// 未加入 / 已退出。
    #[default]
    Left,
    /// 解析失败（TDLib 与生成绑定版本不一致时的兜底）。
    Unknown,
}

impl CommunityMemberStatus {
    /// 创建者或管理员：社区详情里的「设置」入口只对这两种身份显示。
    pub fn is_admin(self) -> bool {
        matches!(
            self,
            CommunityMemberStatus::Creator | CommunityMemberStatus::Administrator { .. }
        )
    }

    /// 创建者：只有 owner 能删除社区（`deleteCommunity` 需要 owner 权限）。
    pub fn is_owner(self) -> bool {
        matches!(self, CommunityMemberStatus::Creator)
    }

    /// 能否在社区中封禁成员（创建者恒有；管理员看 `can_ban_members`）。
    pub fn can_ban_members(self) -> bool {
        match self {
            CommunityMemberStatus::Creator => true,
            CommunityMemberStatus::Administrator {
                can_ban_members, ..
            } => can_ban_members,
            _ => false,
        }
    }

    /// 能否增删社区聊天（封禁拥有社区聊天的成员时还需要这一位）。
    pub fn can_edit_chat_list(self) -> bool {
        match self {
            CommunityMemberStatus::Creator => true,
            CommunityMemberStatus::Administrator {
                can_edit_chat_list, ..
            } => can_edit_chat_list,
            _ => false,
        }
    }

    /// 是否算「社区成员」（详情弹窗「已加入」分段的判据之一）。
    pub fn is_member(self) -> bool {
        matches!(
            self,
            CommunityMemberStatus::Creator
                | CommunityMemberStatus::Administrator { .. }
                | CommunityMemberStatus::Member
        )
    }
}

/// 社区权限（`community.permissions`）。目前 TDLib 只有一个开关。
#[derive(Debug, Clone, Copy, Default)]
pub struct CommunityPermissions {
    /// 普通成员能否增删社区里的聊天（设置页「谁可以添加聊天」）。
    pub can_edit_chat_list: bool,
}

/// 社区对象（`community`）的瘦身视图。
#[derive(Debug, Clone, Default)]
pub struct CommunityInfo {
    pub id: i64,
    /// false 表示社区已不可访问（只能拿到 id / 名称这类基础信息）。
    pub have_access: bool,
    pub name: String,
    /// `community.photo` 是 `chatPhotoInfo`（small/big）。
    pub photo: Option<AvatarPhoto>,
    /// 加入时间 / 创建时间（Unix 秒）。
    pub date: i32,
    pub status: CommunityMemberStatus,
    pub permissions: CommunityPermissions,
    /// 社区的聊天是否在会话列表里折叠成一项。
    pub are_chats_collapsed: bool,
}

/// `communityFullInfo.chats` 里的一条（社区里的一个会话）。
#[derive(Debug, Clone, Default)]
pub struct CommunityChatRef {
    pub chat_id: i64,
    /// 消息历史是否可查看。
    pub can_view_history: bool,
    /// 是否在社区聊天列表里隐藏（仅管理员能收到该标记）。
    pub is_hidden: bool,
}

/// `communityFullInfo` 的瘦身视图（不含通知设置）。
#[derive(Debug, Clone, Default)]
pub struct CommunityFullInfo {
    pub community_id: i64,
    /// `communityFullInfo.photo` 是 `chatPhoto`（sizes 数组）。
    pub photo: Option<AvatarPhoto>,
    pub chats: Vec<CommunityChatRef>,
    pub administrator_count: i32,
    pub banned_count: i32,
    pub add_chat_request_count: i32,
}

impl CommunityFullInfo {
    /// 社区聊天数（入口卡片副标题「N 个聊天」）。
    pub fn chat_count(&self) -> usize {
        self.chats.len()
    }
}

/// UI 需要的紧凑社区视图：名称 / 配色 / 头像 / 聊天数 / 当前身份。
///
/// 入口卡片与服务消息卡片都从这里取，避免各自拼一遍兜底逻辑。
#[derive(Debug, Clone, Default)]
pub struct CommunityDisplay {
    pub id: i64,
    /// 缓存里的名称；缓存还没到 / 名称为空时是空串，调用方回退「社区」。
    pub name: String,
    /// 头像配色序号（无照片时的渐变底）。
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    /// 已知聊天数；full info 没到过时是 0。
    pub chat_count: usize,
    pub is_admin: bool,
    pub is_owner: bool,
}

/// 进程级社区缓存。字段不对外暴露，读写都走下面的自由函数。
#[derive(Default)]
pub(crate) struct Cache {
    /// 社区 id → 社区对象（只存可访问的）。
    infos: HashMap<i64, CommunityInfo>,
    /// 社区 id → 社区全量信息。
    full: HashMap<i64, CommunityFullInfo>,
    /// 聊天 id → 社区 id（来自 full info；资料页入口卡片靠它兜底反查）。
    chat_community: HashMap<i64, i64>,
    /// UI 主动要求拉取 full info 的社区 id（服务消息卡片 / 资料页入口卡发现未缓存时登记）。
    wanted: HashSet<i64>,
    /// 名称 / 可访问状态每次变更就递增；消息行缓存用它发现服务文案需要重绘。
    revision: u64,
}

fn cache() -> &'static RwLock<Cache> {
    static CACHE: OnceLock<RwLock<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        // 示例数据构建：首次访问缓存时就把演示社区灌进缓存
        // （app/init.rs 不归本模块维护，没有 demo 启动钩子，懒初始化更省事）。
        #[cfg(feature = "demo")]
        let cache = {
            let mut seeded = Cache::default();
            seed_demo(&mut seeded);
            seeded
        };
        #[cfg(not(feature = "demo"))]
        let cache = Cache::default();
        RwLock::new(cache)
    })
}

/// 示例数据构建：把 mock 里的演示社区灌进缓存
/// （没有 demo 启动钩子可挂，懒惰初始化）。
#[cfg(feature = "demo")]
fn seed_demo(cache: &mut Cache) {
    let (info, full) = crate::store::mock::demo_community();
    let community_id = info.id;
    cache.infos.insert(community_id, info);
    for chat in &full.chats {
        cache.chat_community.insert(chat.chat_id, community_id);
    }
    cache.full.insert(community_id, full);
}

/// 读缓存（中毒锁按「上一次写入的数据仍然可用」处理，不 panic）。
fn read<R>(f: impl FnOnce(&Cache) -> R) -> R {
    let guard = cache().read().unwrap_or_else(|error| error.into_inner());
    f(&guard)
}

/// 写缓存。
fn write<R>(f: impl FnOnce(&mut Cache) -> R) -> R {
    let mut guard = cache().write().unwrap_or_else(|error| error.into_inner());
    f(&mut guard)
}

// ── 查询 ────────────────────────────────────────────────────

/// 取社区对象（克隆；调用方通常只看几个字段）。
pub fn info(community_id: i64) -> Option<CommunityInfo> {
    read(|cache| cache.infos.get(&community_id).cloned())
}

/// 按精确社区 id 取可显示名称；缓存未命中、不可访问或名称为空白时返回 None。
///
/// 服务消息只能使用消息自身携带的 `community_id` 查询，不能回退到当前会话
/// 所属社区或其它近似 id，否则历史消息会显示成另一个社区。
pub fn name(community_id: i64) -> Option<String> {
    if community_id <= 0 {
        return None;
    }
    read(|cache| {
        cache
            .infos
            .get(&community_id)
            .map(|info| info.name.trim().to_owned())
            .filter(|name| !name.is_empty())
    })
}

/// 社区名称缓存版本：每次 update / remove / clear 后变化，供消息行缓存失效。
pub fn revision() -> u64 {
    read(|cache| cache.revision)
}

/// 取社区全量信息。
pub fn full(community_id: i64) -> Option<CommunityFullInfo> {
    read(|cache| cache.full.get(&community_id).cloned())
}

/// 聊天所属社区：优先 full info 里的映射，其次扫已缓存社区对象的聊天列表。
pub fn community_for_chat(chat_id: i64) -> Option<i64> {
    read(|cache| cache.chat_community.get(&chat_id).copied())
}

/// UI 用的紧凑视图：只要社区有任一缓存（对象或 full info）就返回 Some。
///
/// 名称可能还是空串（`updateCommunity` 未到），调用方按「社区」兜底。
pub fn display(community_id: i64) -> Option<CommunityDisplay> {
    read(|cache| {
        let info = cache.infos.get(&community_id);
        let full = cache.full.get(&community_id);
        if info.is_none() && full.is_none() {
            return None;
        }
        let name = info.map(|info| info.name.clone()).unwrap_or_default();
        let photo = info
            .and_then(|info| info.photo.clone())
            .or_else(|| full.and_then(|full| full.photo.clone()));
        let accent = if name.is_empty() {
            community_id.rem_euclid(8) as u8
        } else {
            crate::theme::avatar_color_index(&name) as u8
        };
        let status = info.map(|info| info.status).unwrap_or_default();
        Some(CommunityDisplay {
            id: community_id,
            name,
            accent,
            photo,
            chat_count: full.map(CommunityFullInfo::chat_count).unwrap_or(0),
            is_admin: status.is_admin(),
            is_owner: status.is_owner(),
        })
    })
}

/// UI 发现「需要这个社区的 full info」时登记（服务消息卡片 / 资料页入口卡未缓存时）。
///
/// App 每帧取一次（[take_wanted]）再决定是否真的发 `getCommunityFullInfo`：
/// UI 层不直接发 TDLib 请求，和现有的 UI → App 事件流保持同一条边界。
pub fn want(community_id: i64) {
    if community_id <= 0 {
        return;
    }
    write(|cache| {
        cache.wanted.insert(community_id);
    });
}

/// 取走本帧登记过的需求（清空，避免同一次需求重复入队）。
pub fn take_wanted() -> Vec<i64> {
    write(|cache| cache.wanted.drain().collect())
}

// ── 写入 ────────────────────────────────────────────────────

/// 解析 `updateCommunity` 里的 `community` 对象（不写缓存）。
///
/// 供 apply_update 复用。
pub fn from_update(update: &Value) -> Option<CommunityInfo> {
    update.get("community").and_then(info_from_json)
}

/// 解析 `updateCommunity` 并写进缓存。
///
/// 返回解析出的社区 id（用来给上层判断是不是当前打开的社区）。
pub fn apply_update(update: &Value) -> Option<i64> {
    let parsed = from_update(update)?;
    let id = parsed.id;
    write(|cache| {
        if parsed.have_access {
            // 名称/头像以对象为准；full info 不动。
            cache.infos.insert(id, parsed);
        } else {
            // 不可访问：直接从缓存删除（不能给任何方法传这个 id）。
            cache.infos.remove(&id);
        }
        cache.revision = cache.revision.wrapping_add(1);
    });
    Some(id)
}

/// 解析 `updateCommunityFullInfo` 并合并进缓存。
pub fn apply_full_update(update: &Value) -> Option<i64> {
    let community_id = int_field(update, "community_id")?;
    let full = update.get("community_full_info")?;
    store_full_json(community_id, full);
    Some(community_id)
}

/// 把 `communityFullInfo` JSON（或 `updateCommunityFullInfo.community_full_info`）
/// 写进缓存，同时刷新「聊天 → 社区」映射。
pub fn store_full_json(community_id: i64, full: &Value) {
    let Some(parsed) = full_from_json(community_id, full) else {
        return;
    };
    let chat_ids: Vec<i64> = parsed.chats.iter().map(|chat| chat.chat_id).collect();
    write(|cache| {
        // 聊天可能从社区移除：先清掉这个社区旧的映射，再按新列表重建，
        // 否则被移除的聊天会一直反查到旧社区（资料页入口卡错误显示）。
        cache
            .chat_community
            .retain(|_, owner| *owner != community_id);
        for chat_id in chat_ids {
            cache.chat_community.insert(chat_id, community_id);
        }
        cache.full.insert(community_id, parsed);
    });
}

/// 从缓存移除社区（`have_access == false` / 已删除）。
pub fn remove(community_id: i64) {
    write(|cache| {
        cache.infos.remove(&community_id);
        cache.full.remove(&community_id);
        cache
            .chat_community
            .retain(|_, owner| *owner != community_id);
        cache.revision = cache.revision.wrapping_add(1);
    });
}

/// 清空整个缓存（账户切换 / TDLib 重建用）。
pub fn clear() {
    write(|cache| {
        cache.infos.clear();
        cache.full.clear();
        cache.chat_community.clear();
        cache.wanted.clear();
        cache.revision = cache.revision.wrapping_add(1);
    });
}

/// 缓存里第一个社区 id（调试钩子用：TD_COMMUNITY 打开示例社区）。
pub fn first_id() -> Option<i64> {
    read(|cache| cache.infos.keys().min().copied())
}

// ── JSON 解析 ───────────────────────────────────────────────

/// 解析 `community` 对象（`community` 构造器）。
pub fn info_from_json(value: &Value) -> Option<CommunityInfo> {
    let id = int_field(value, "id")?;
    if id <= 0 {
        return None;
    }
    Some(CommunityInfo {
        id,
        have_access: value
            .get("have_access")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        name: value
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        photo: parse_chat_photo_info(value.get("photo")),
        date: int_field(value, "date").unwrap_or(0) as i32,
        status: parse_status(value.get("status")),
        permissions: parse_permissions(value.get("permissions")),
        are_chats_collapsed: value
            .get("are_chats_collapsed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// 解析 `communityFullInfo` 对象。
pub fn full_from_json(community_id: i64, value: &Value) -> Option<CommunityFullInfo> {
    let chats = value
        .get("chats")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(parse_community_chat).collect())
        .unwrap_or_default();
    Some(CommunityFullInfo {
        community_id,
        photo: parse_chat_photo(value.get("photo")),
        chats,
        administrator_count: int_field(value, "administrator_count").unwrap_or(0) as i32,
        banned_count: int_field(value, "banned_count").unwrap_or(0) as i32,
        add_chat_request_count: int_field(value, "add_chat_request_count").unwrap_or(0) as i32,
    })
}

fn parse_community_chat(value: &Value) -> Option<CommunityChatRef> {
    Some(CommunityChatRef {
        chat_id: int_field(value, "chat_id")?,
        can_view_history: value
            .get("can_view_history")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        is_hidden: value
            .get("is_hidden")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn parse_status(value: Option<&Value>) -> CommunityMemberStatus {
    let Some(value) = value else {
        return CommunityMemberStatus::Unknown;
    };
    match value.get("@type").and_then(Value::as_str) {
        Some("communityMemberStatusCreator") => CommunityMemberStatus::Creator,
        Some("communityMemberStatusAdministrator") => CommunityMemberStatus::Administrator {
            can_be_edited: value
                .get("can_be_edited")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            can_ban_members: value
                .pointer("/rights/can_ban_members")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            can_edit_chat_list: value
                .pointer("/rights/can_edit_chat_list")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        Some("communityMemberStatusMember") => CommunityMemberStatus::Member,
        Some("communityMemberStatusRestricted") => CommunityMemberStatus::Restricted,
        Some("communityMemberStatusBanned") => CommunityMemberStatus::Banned,
        Some("communityMemberStatusLeft") => CommunityMemberStatus::Left,
        _ => CommunityMemberStatus::Unknown,
    }
}

fn parse_permissions(value: Option<&Value>) -> CommunityPermissions {
    let Some(value) = value else {
        return CommunityPermissions::default();
    };
    CommunityPermissions {
        can_edit_chat_list: value
            .get("can_edit_chat_list")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

/// `chatPhotoInfo`（small/big）→ AvatarPhoto。
fn parse_chat_photo_info(value: Option<&Value>) -> Option<AvatarPhoto> {
    let value = value.filter(|value| !value.is_null())?;
    AvatarPhoto::from_profile_photo(value, 160).or_else(|| AvatarPhoto::from_json(value, 160))
}

/// `chatPhoto`（sizes 数组）→ AvatarPhoto。
fn parse_chat_photo(value: Option<&Value>) -> Option<AvatarPhoto> {
    let value = value.filter(|value| !value.is_null())?;
    AvatarPhoto::from_json(value, 160).or_else(|| AvatarPhoto::from_profile_photo(value, 160))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn community_update(id: i64, name: &str) -> Value {
        serde_json::json!({"community": {
            "id": id,
            "have_access": true,
            "name": name,
            "photo": null,
            "date": 0,
            "status": {"@type": "communityMemberStatusMember"},
            "permissions": {"can_edit_chat_list": false},
            "are_chats_collapsed": false
        }})
    }

    #[test]
    fn exact_name_revision_and_account_reset() {
        clear();
        apply_update(&community_update(101, "Alpha"));
        assert_eq!(name(101).as_deref(), Some("Alpha"));
        assert_eq!(name(202), None);
        assert_eq!(name(0), None);
        let before = revision();
        apply_update(&community_update(101, "Beta"));
        assert_ne!(revision(), before);
        assert_eq!(name(101).as_deref(), Some("Beta"));
        clear();
        assert_eq!(name(101), None);
    }

    #[test]
    fn blank_name_is_empty() {
        clear();
        apply_update(&community_update(303, "   "));
        assert_eq!(name(303), None);
        clear();
    }
}
