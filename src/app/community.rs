//! 社区（Community）功能的 App 接线：缓存刷新、TDLib 请求调度、详情 / 设置弹窗渲染与动作处理。
//!
//! 页面树本体在 `ui::overlays::community_dialogs`（纯 UI：输入 Data、输出 Action），
//! 三张折叠卡头像在 `ui::components::community_avatar`；本文件是 App 侧胶水：
//! - `community_frame`：每帧在主内容区之后绘制全局弹窗，并消费 UI 层登记的打开请求；
//! - 请求 key 约定（`@extra` 原样回传，updates 按 `community:` 前缀分流）：
//!   - `community:full:{id}`：`getCommunityFullInfo`；
//!   - `community:chat:{id}:{chat_id}`：逐聊天 `getChat`（标题 / 头像 / 预览 / 类型）；
//!   - `community:sg:{id}:{chat_id}`：逐聊天 `getSupergroup`（成员身份 → 已加入）；
//!   - `community:set_name|set_photo|set_permissions:{id}`：设置页保存动作；
//!   - `community:delete:{id}`：删除社区。
//!
//! 状态放在进程级 `Mutex` 里（`App` 的构造字面量在 `app/init.rs`，不归本模块维护），
//! 与 `store::community` 的进程级缓存互相独立：store 只存 TDLib 数据，这里存弹窗 UI 状态、
//! 在飞请求与逐聊天行缓存。读数据一律从 store 现取，保证 update 推送后下一帧就能刷新。

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use eframe::egui::{self, Ui};
use serde_json::Value;

use crate::store::community;
use crate::store::models::{AvatarPhoto, ChatKind};
use crate::tdlib::api::td_api as td;
use crate::tdlib::api::TdRequest;
use crate::tdlib::queue::Priority;
use crate::ui::overlays::community_dialogs::{
    self, CommunityChatRowData, CommunityDetailAction, CommunityDetailData, CommunityDetailState,
    CommunitySettingsAction, CommunitySettingsData, CommunitySettingsState,
};

use super::*;

/// 社区详情 / 设置弹窗的遮罩层 id（egui Area 用）。
const OVERLAY_ID: &str = "tdeeeg-community-overlay";

/// 一个社区聊天行（详情 / 设置两个弹窗共用，来自 `getChat` + `getSupergroup`）。
#[derive(Debug, Clone)]
struct ChatRow {
    chat_id: i64,
    title: String,
    accent: u8,
    photo: Option<AvatarPhoto>,
    /// 最后一条消息的纯文本预览（getChat 的 `last_message`，无文字内容时为空）。
    preview: String,
    /// 最后一条消息时间文案（`chat_time_text` 同款的相对时间）。
    time: String,
    /// 类型徽标：频道 / 群组 / 机器人 / 私聊。
    type_label: String,
    /// 社区聊天列表里是否隐藏（仅管理员能收到该标记）。
    hidden: bool,
    /// 是否已在聊天内（超级群 / 频道看成员身份，机器人的私聊天然已加入）。
    joined: bool,
    /// 成员身份是否已经拿到（false = `getSupergroup` 还没回，UI 按「可查看」分段临时归类）。
    joined_known: bool,
    /// 超级群 id（=0 表示不是超级群 / 频道，不需要再查成员身份）。
    supergroup_id: i64,
}

/// 待发送的社区请求（在 UI 锁外翻译成 TDLib 请求）。
#[derive(Debug, Clone)]
enum CommunityRequest {
    FullInfo(i64),
    Chat {
        community_id: i64,
        chat_id: i64,
    },
    Supergroup {
        community_id: i64,
        chat_id: i64,
        supergroup_id: i64,
    },
}

impl CommunityRequest {
    fn key(&self) -> String {
        match self {
            CommunityRequest::FullInfo(community_id) => full_key(*community_id),
            CommunityRequest::Chat {
                community_id,
                chat_id,
            } => chat_key(*community_id, *chat_id),
            CommunityRequest::Supergroup {
                community_id,
                chat_id,
                ..
            } => supergroup_key(*community_id, *chat_id),
        }
    }
}

/// 弹窗运行时状态（进程级单例）。
#[derive(Default)]
struct CommunityUiState {
    /// 详情弹窗状态（open / settings_open 由本模块维护）。
    detail: CommunityDetailState,
    /// 设置弹窗状态（输入草稿等由 UI 层维护）。
    settings: CommunitySettingsState,
    /// 当前弹窗对应的社区 id（0 = 没有）。
    community_id: i64,
    /// 逐聊天行缓存：chat_id → 行数据。
    rows: HashMap<i64, ChatRow>,
    /// 行顺序（= `communityFullInfo.chats` 的顺序；详情弹窗按它排版）。
    chat_order: Vec<i64>,
    /// 在飞请求 key（带完整 `community:` 前缀，回包时按它移除）。
    pending: HashSet<String>,
    /// 设置页「保存」批次里还在飞的请求数：全部回 ok 才 toast 一次成功。
    save_pending: u32,
    /// 保存批次是否有失败（失败只 toast error，成功不再补提示）。
    save_failed: bool,
    /// 保存中（设置弹窗右上角保存钮禁用）。
    saving: bool,
    /// 选好的本地头像文件 + 解码后的预览纹理（PickPhoto 后由 App 加载）。
    photo_preview_path: Option<std::path::PathBuf>,
    photo_preview: Option<egui::TextureHandle>,
}

fn ui_state() -> &'static Mutex<CommunityUiState> {
    static STATE: OnceLock<Mutex<CommunityUiState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(CommunityUiState::default()))
}

/// 访问弹窗状态（中毒锁按「数据仍可复用」处理，不 panic）。
fn with_ui<R>(f: impl FnOnce(&mut CommunityUiState) -> R) -> R {
    let mut guard = ui_state().lock().unwrap_or_else(|error| error.into_inner());
    f(&mut guard)
}

// ── 请求 key ────────────────────────────────────────────────

fn full_key(community_id: i64) -> String {
    format!("community:full:{community_id}")
}

fn chat_key(community_id: i64, chat_id: i64) -> String {
    format!("community:chat:{community_id}:{chat_id}")
}

fn supergroup_key(community_id: i64, chat_id: i64) -> String {
    format!("community:sg:{community_id}:{chat_id}")
}

fn set_name_key(community_id: i64) -> String {
    format!("community:set_name:{community_id}")
}

fn set_photo_key(community_id: i64) -> String {
    format!("community:set_photo:{community_id}")
}

fn set_permissions_key(community_id: i64) -> String {
    format!("community:set_permissions:{community_id}")
}

fn delete_key(community_id: i64) -> String {
    format!("community:delete:{community_id}")
}

// ── 打开 / 关闭 ─────────────────────────────────────────────

/// 打开社区详情弹窗（资料页入口卡 / 服务消息卡片 / 调试钩子都走这里）。
pub(crate) fn open_community(community_id: i64) {
    if community_id <= 0 {
        return;
    }
    with_ui(|state| {
        if state.community_id != community_id {
            // 换了社区：逐聊天行缓存作废，避免把上一个社区的标题 / 头像贴进来。
            state.rows.clear();
            state.chat_order.clear();
            state.photo_preview = None;
            state.photo_preview_path = None;
            state.saving = false;
            state.save_pending = 0;
            state.save_failed = false;
        }
        state.community_id = community_id;
        state.detail.open = true;
        state.detail.settings_open = false;
        state.settings.open = false;
    });
    // 名称 / 头像 / 聊天数：缓存没命中时由本模块主动拉 `getCommunityFullInfo`。
    community::want(community_id);
}

/// 关闭社区弹窗（详情与设置一起关；避免设置弹窗盖在空壳上）。
pub(crate) fn close_community() {
    with_ui(|state| {
        state.detail.open = false;
        state.detail.settings_open = false;
        state.settings.open = false;
        state.saving = false;
    });
}

/// 当前是否有社区弹窗打开（egui_ui 用它决定要不要保持动画帧率、是否继续拉数据）。
pub(crate) fn is_open() -> bool {
    with_ui(|state| state.detail.open)
}

/// Android 系统返回键：社区弹窗逐级返回（设置 → 详情 → 关闭）。
///
/// 返回 true 表示消费了一次返回；调用前用 [`is_open`] 判断是否还存在可返回层级。
pub(crate) fn close_back_layer() -> bool {
    with_ui(|state| {
        if !state.detail.open {
            return false;
        }
        if state.detail.settings_open || state.settings.open {
            // 设置弹窗盖在详情之上：第一次返回只收设置，详情保持打开。
            state.detail.settings_open = false;
            state.settings.open = false;
            state.settings.confirm_delete = false;
            return true;
        }
        state.detail.open = false;
        state.detail.settings_open = false;
        state.settings.open = false;
        state.saving = false;
        true
    })
}

/// 清空账号绑定的社区缓存与弹窗运行态；切换账户 / 重建 TDLib 时调用。
pub(crate) fn reset_account_state() {
    with_ui(|state| {
        *state = CommunityUiState::default();
    });
    if let Ok(mut slot) = debug_open_slot().lock() {
        *slot = None;
    }
    community::clear();
}

/// 打开设置弹窗（详情弹窗右上角设置钮 → 这里）。
fn open_community_settings(community_id: i64) {
    if community_id <= 0 {
        return;
    }
    with_ui(|state| {
        state.community_id = community_id;
        state.detail.open = true;
        state.detail.settings_open = true;
        state.settings.open = true;
        state.settings.confirm_delete = false;
        state.settings.error = None;
        state.settings.picked_photo = None;
        state.photo_preview = None;
        state.photo_preview_path = None;
        let info = community::info(community_id);
        let fallback = crate::i18n::tr_owned("own.community.title");
        let name = info
            .as_ref()
            .map(|info| info.name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or(fallback);
        state.settings.edit_name = name;
        state.settings.who_add_all_members = info
            .as_ref()
            .map(|info| info.permissions.can_edit_chat_list)
            .unwrap_or(false);
    });
    community::want(community_id);
}

// ── 调试钩子（仅 debug / demo）──────────────────────────────

/// 调试钩子是否有待打开的模式（`TD_COMMUNITY=detail|settings`，见 `app/ui_state.rs`）。
fn debug_open_slot() -> &'static Mutex<Option<String>> {
    static SLOT: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// 登记 `TD_COMMUNITY` 的模式（启动早期记录，等首屏就绪后再打开）。
pub(crate) fn set_debug_open(mode: String) {
    let mode = mode.trim().to_ascii_lowercase();
    if mode.is_empty() {
        return;
    }
    if let Ok(mut slot) = debug_open_slot().lock() {
        *slot = Some(mode);
    }
}

/// egui_ui 首屏就绪后取走调试模式。
pub(crate) fn take_debug_open() -> Option<String> {
    debug_open_slot()
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}

/// 打开调试用的示例社区弹窗：优先用缓存里第一个社区（demo 灌了 7001「EGUI 社区」），
/// 缓存还没有时退回任务书里的示例 id 7001（真实链路会走正常的失败 toast）。
pub(crate) fn open_debug_community(mode: &str) {
    let community_id = community::first_id().unwrap_or(7001);
    open_community(community_id);
    if mode.trim().eq_ignore_ascii_case("settings") {
        open_community_settings(community_id);
    }
}

// ── 每帧入口 ────────────────────────────────────────────────

impl App {
    /// 社区弹窗的帧入口：消费 UI 请求 → 发 TDLib 请求 → 渲染弹窗 → 处理动作。
    ///
    /// 调用点：`app/egui_ui.rs` 的 `ui()`，在左右两栏画完之后、Toast 之前
    /// （全局模态，盖在内容区之上）。
    pub(crate) fn community_frame(&mut self, ui: &mut Ui) {
        // 1) UI 层登记的打开请求（资料页入口卡 / 服务消息卡片）。
        if let Some(community_id) =
            crate::ui::components::community_avatar::take_open_request(ui.ctx())
        {
            open_community(community_id);
        }
        // 2) TD_COMMUNITY 调试钩子（等首屏就绪后由 egui_ui 调到这里）。
        if let Some(mode) = take_debug_open() {
            open_debug_community(&mode);
        }
        // 3) 缓存未命中登记（入口卡 / 服务消息卡片 / 资料页）→ 主动拉 full info。
        //    必须在 is_open 之前消费：入口卡 / 服务消息卡片弹窗没开时也要能触发拉取。
        for community_id in community::take_wanted() {
            self.request_community_full(community_id);
        }
        if !is_open() {
            return;
        }
        // 4) 头像预览：PickPhoto 选了本地文件后解码成纹理（需要 egui ctx）。
        self.prepare_community_photo_preview(ui.ctx());
        // 示例数据构建没有 TDLib 回包：直接用会话缓存里的示例会话拼出详情 / 设置行。
        #[cfg(feature = "demo")]
        self.seed_demo_community_rows();
        // 5) 发请求（锁外翻译成 TDLib 请求）+ 标记在飞。示例构建没有后端，跳过。
        if !self.mock {
            let requests = with_ui(plan_community_requests);
            for request in requests {
                let key = request.key();
                let td_request: TdRequest = match request {
                    CommunityRequest::FullInfo(community_id) => {
                        td::get_community_full_info(community_id).into()
                    }
                    CommunityRequest::Chat { chat_id, .. } => td::get_chat(chat_id).into(),
                    CommunityRequest::Supergroup { supergroup_id, .. } => {
                        td::get_supergroup(supergroup_id).into()
                    }
                };
                self.queue_community_key(key, td_request);
            }
        }
        // 6) 渲染 + 收集动作（整帧只取一次锁，避免嵌套死锁）。
        let screen = ui.ctx().viewport_rect();
        let (detail_actions, settings_actions) = egui::Area::new(egui::Id::unique(OVERLAY_ID))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::Pos2::ZERO)
            .interactable(true)
            .show(ui.ctx(), |area| {
                area.set_min_size(screen.size());
                area.set_max_size(screen.size());
                with_ui(|state| {
                    if !state.detail.open {
                        return (Vec::new(), Vec::new());
                    }
                    refresh_chat_order(state);
                    let data = detail_data(state);
                    let detail_actions =
                        community_dialogs::detail_dialog(area, &data, &mut state.detail);
                    let mut settings_actions = Vec::new();
                    if state.settings.open {
                        let data = settings_data(state);
                        settings_actions =
                            community_dialogs::settings_dialog(area, &data, &mut state.settings);
                    }
                    (detail_actions, settings_actions)
                })
            })
            .inner;
        // 7) 动作处理（锁外：要发请求 / 打开会话 / toast）。
        for action in detail_actions {
            self.handle_community_detail_action(action);
        }
        for action in settings_actions {
            self.handle_community_settings_action(action);
        }
    }

    /// 入队一个社区请求并登记在飞 key；返回 true 表示「已入队或本来就在飞」（会有回包）。
    fn queue_community_key(&mut self, key: String, request: TdRequest) -> bool {
        let fresh = with_ui(|state| state.pending.insert(key.clone()));
        if !fresh {
            // 同 key 已经在飞：回包会去掉 pending，这里直接算成功。
            return true;
        }
        // push 返回 false 有两种：队列里已有同 key（仍会回包，保持 pending），
        // 或者队列满 / 请求非法（永远不会回包，必须把 pending 撤掉，否则永远加载中）。
        let queued = self.queue.push(key.clone(), Priority::High, request);
        if !queued && !self.queue.contains(&key) {
            with_ui(|state| {
                state.pending.remove(&key);
            });
            return false;
        }
        true
    }

    /// 主动拉某个社区的 full info（入口卡片 / 服务消息卡片发现缓存未命中时）。
    fn request_community_full(&mut self, community_id: i64) {
        if community_id <= 0 {
            return;
        }
        self.queue_community_key(
            full_key(community_id),
            td::get_community_full_info(community_id).into(),
        );
    }

    /// 示例数据构建（`--features demo`）：没有 TDLib 后端，直接用会话缓存里的示例会话
    /// 拼出社区详情 / 设置弹窗的行，截图能看到真实的三段列表（已加入 / 可查看 / 隐藏）。
    #[cfg(feature = "demo")]
    fn seed_demo_community_rows(&mut self) {
        let community_id = with_ui(|state| state.community_id);
        let Some(full) = community::full(community_id) else {
            return;
        };
        let mut rows: Vec<(i64, ChatRow)> = Vec::new();
        for chat_ref in &full.chats {
            let Some(item) = self.chats.get(chat_ref.chat_id).cloned() else {
                continue;
            };
            let type_label = chat_type_label(item.kind);
            rows.push((
                chat_ref.chat_id,
                ChatRow {
                    chat_id: item.id,
                    title: item.title,
                    accent: item.accent,
                    photo: item.photo,
                    preview: item.last_message,
                    time: item.time_text,
                    type_label,
                    hidden: chat_ref.is_hidden,
                    // 示例里 1005「前端摸鱼群」放在「可查看」分段，方便一帧截到三段；
                    // 其它会话按已加入处理（真实模式由 getSupergroup 的成员身份决定）。
                    joined: chat_ref.chat_id != 1005,
                    joined_known: true,
                    supergroup_id: item.supergroup_id.unwrap_or(0),
                },
            ));
        }
        with_ui(|state| {
            for (chat_id, row) in rows {
                state.rows.entry(chat_id).or_insert(row);
            }
        });
    }

    /// 解码设置页选好的本地头像，转成 egui 纹理（每帧最多一次）。
    fn prepare_community_photo_preview(&mut self, ctx: &egui::Context) {
        let path = with_ui(|state| {
            if state.photo_preview.is_some() {
                return None;
            }
            state.photo_preview_path.clone()
        });
        let Some(path) = path else {
            return;
        };
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("[community] 读取头像文件失败 {error}");
                with_ui(|state| {
                    state.settings.error = Some("own.community.image_read_failed".to_owned())
                });
                return;
            }
        };
        let Ok(image) = image::load_from_memory(&bytes) else {
            with_ui(|state| state.settings.error = Some("OpenImageUnsupported".to_owned()));
            return;
        };
        let rgba = image.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        let texture = ctx.load_texture(
            format!("community-avatar-preview-{}", path.display()),
            color_image,
            egui::TextureOptions::LINEAR,
        );
        with_ui(|state| {
            state.photo_preview = Some(texture);
            state.settings.error = None;
        });
    }

    // ── 回包路由（updates.rs 调用）──────────────────────────

    /// 处理带 `community:` 前缀 @extra 的 TDLib 回包；返回 true 表示已消费。
    pub(super) fn handle_community_response(
        &mut self,
        kind: &str,
        update: &Value,
        extra: &str,
    ) -> bool {
        let Some(rest) = extra.strip_prefix("community:") else {
            return false;
        };
        // 任何回包都先解除在飞标记（updates 里已经对队列 `done` 过了）。
        with_ui(|state| {
            state.pending.remove(extra);
        });
        let mut parts = rest.split(':');
        let action = parts.next().unwrap_or_default();
        let community_id = parts
            .next()
            .and_then(|part| part.parse::<i64>().ok())
            .unwrap_or(0);
        match action {
            "full" => {
                if kind != "communityFullInfo" {
                    return false;
                }
                community::store_full_json(community_id, update);
                with_ui(|state| {
                    if state.community_id == community_id {
                        // 全量信息到了：行顺序下一帧由 refresh_chat_order 同步。
                        state.settings.error = None;
                    }
                });
            }
            "chat" => {
                if kind != "chat" {
                    return false;
                }
                let chat_id = parts
                    .next()
                    .and_then(|part| part.parse::<i64>().ok())
                    .unwrap_or(0);
                if let Some(row) = row_from_chat_json(community_id, chat_id, update) {
                    // 并进全局会话缓存：详情弹窗里点开某个聊天时，消息区 / 顶栏要能找到 ChatItem。
                    let chat = update
                        .get("chat")
                        .filter(|chat| chat.get("@type").and_then(Value::as_str) == Some("chat"))
                        .unwrap_or(update);
                    self.chats.insert_from_json(chat, &self.users);
                    with_ui(|state| {
                        if state.community_id == community_id {
                            state.rows.insert(chat_id, row);
                        }
                    });
                }
            }
            "sg" => {
                if kind != "supergroup" {
                    return false;
                }
                let chat_id = parts
                    .next()
                    .and_then(|part| part.parse::<i64>().ok())
                    .unwrap_or(0);
                let (is_member, known) = supergroup_membership(update);
                with_ui(|state| {
                    if state.community_id != community_id {
                        return;
                    }
                    if let Some(row) = state.rows.get_mut(&chat_id) {
                        if known {
                            row.joined = is_member;
                        }
                        // 身份解析失败也结束等待（否则 plan 每帧都会重发 getSupergroup）。
                        row.joined_known = true;
                    }
                });
            }
            "set_name" | "set_photo" | "set_permissions" => {
                if kind != "ok" {
                    return false;
                }
                self.finish_community_save(community_id, true, None);
            }
            "delete" => {
                if kind != "ok" {
                    return false;
                }
                community::remove(community_id);
                // 资料页当前若正显示这个社区，入口卡片随之消失。
                if let Some(profile) = self.profile_page.as_mut() {
                    if profile.community_id == community_id {
                        profile.community_id = 0;
                    }
                }
                close_community();
                crate::ui::components::toast::success("own.community.deleted");
            }
            _ => return false,
        }
        true
    }

    /// 社区请求失败：清在飞标记 / 加载态，按动作类型 toast。
    pub(super) fn handle_community_error(&mut self, extra: &str, message: &str) {
        with_ui(|state| {
            state.pending.remove(extra);
        });
        if extra.starts_with("community:set_") {
            self.finish_community_save(0, false, Some(message));
            return;
        }
        if extra.starts_with("community:delete:") {
            with_ui(|state| {
                state.saving = false;
                state.settings.error = Some(crate::i18n::tr_named(
                    "own.community.delete_failed",
                    &[("message", message)],
                ));
            });
            crate::ui::components::toast::error(crate::i18n::tr_named(
                "own.community.delete_failed",
                &[("message", message)],
            ));
            return;
        }
        // 加载类失败：详情 / 设置弹窗保持「空态」，toast 只提示一次（逐聊天失败不打扰）。
        if extra.starts_with("community:full:") {
            with_ui(|state| {
                state.settings.error = Some(crate::i18n::tr_named(
                    "own.community.load_failed",
                    &[("message", message)],
                ));
            });
            crate::ui::components::toast::error(crate::i18n::tr_named(
                "own.community.load_failed",
                &[("message", message)],
            ));
        } else {
            eprintln!("[community] 请求失败 {extra}: {message}");
        }
    }

    /// 设置页保存批次的一路回包：计数减一，全部结束再统一提示。
    fn finish_community_save(&mut self, _community_id: i64, ok: bool, message: Option<&str>) {
        let (done, failed) = with_ui(|state| {
            state.save_pending = state.save_pending.saturating_sub(1);
            if !ok {
                state.save_failed = true;
                if let Some(message) = message {
                    state.settings.error = Some(crate::i18n::tr_named(
                        "own.community.save_failed",
                        &[("message", message)],
                    ));
                }
            }
            (state.save_pending == 0, state.save_failed)
        });
        if !done {
            return;
        }
        with_ui(|state| {
            state.saving = false;
        });
        if failed {
            crate::ui::components::toast::error("own.community.settings_save_failed");
        } else {
            crate::ui::components::toast::success("own.community.settings_saved");
        }
    }

    // ── 动作处理 ────────────────────────────────────────────

    fn handle_community_detail_action(&mut self, action: CommunityDetailAction) {
        match action {
            CommunityDetailAction::OpenChat(chat_id) => {
                close_community();
                if chat_id > 0 {
                    self.request_page_transition(
                        crate::ui::layout::page_transition::Direction::Forward,
                        move |app| {
                            app.close_profile();
                            app.route = Route::Chats;
                            app.open_chat(chat_id);
                        },
                    );
                }
            }
            CommunityDetailAction::OpenSettings => {
                let community_id = with_ui(|state| state.community_id);
                open_community_settings(community_id);
            }
            CommunityDetailAction::Close => close_community(),
        }
    }

    fn handle_community_settings_action(&mut self, action: CommunitySettingsAction) {
        match action {
            CommunitySettingsAction::OpenChat(chat_id) => {
                close_community();
                if chat_id > 0 {
                    self.request_page_transition(
                        crate::ui::layout::page_transition::Direction::Forward,
                        move |app| {
                            app.close_profile();
                            app.route = Route::Chats;
                            app.open_chat(chat_id);
                        },
                    );
                }
            }
            CommunitySettingsAction::PickPhoto => self.pick_community_photo(),
            CommunitySettingsAction::Save => self.save_community_settings(),
            CommunitySettingsAction::Delete => self.delete_community(),
            CommunitySettingsAction::Close => {
                with_ui(|state| {
                    state.settings.open = false;
                    state.detail.settings_open = false;
                    state.settings.confirm_delete = false;
                    state.settings.error = None;
                });
            }
        }
    }

    /// 「更改头像」：打开文件选择器；选完只记路径，纹理在下一帧
    /// `prepare_community_photo_preview` 里解。Android 结果由 App 轮询后调
    /// [Self::community_apply_photo] 落地。
    fn pick_community_photo(&mut self) {
        let dialog = crate::filedlg::FileDialog::new(crate::filedlg::PickPurpose::CommunityPhoto)
            .add_filter("Image", &["jpg", "jpeg", "png", "webp"])
            .pick_file();
        if let crate::filedlg::PickFile::Picked(path) = dialog {
            self.community_apply_photo(path);
        }
    }

    /// 社区头像选好后的落地：写入弹窗草稿并清空旧预览。
    pub(crate) fn community_apply_photo(&mut self, path: std::path::PathBuf) {
        with_ui(|state| {
            state.settings.picked_photo = Some(path.clone());
            state.photo_preview_path = Some(path);
            state.photo_preview = None;
            state.settings.error = None;
        });
    }

    /// 设置页「保存」：从 UI 状态读草稿，自己算 diff 后分别发 setCommunityName /
    /// setCommunityPhoto / setCommunityPermissions。
    fn save_community_settings(&mut self) {
        let (community_id, edit_name, who_add, picked_photo) = with_ui(|state| {
            (
                state.community_id,
                state.settings.edit_name.trim().to_owned(),
                state.settings.who_add_all_members,
                state.settings.picked_photo.clone(),
            )
        });
        if community_id <= 0 {
            return;
        }
        let info = community::info(community_id);
        let saved_name = info
            .as_ref()
            .map(|info| info.name.trim().to_owned())
            .unwrap_or_default();
        let saved_who_add = info
            .as_ref()
            .map(|info| info.permissions.can_edit_chat_list)
            .unwrap_or(false);
        let mut sent = 0u32;
        if !edit_name.is_empty() && edit_name != saved_name {
            if self.queue_community_key(
                set_name_key(community_id),
                td::set_community_name(community_id, edit_name.clone()).into(),
            ) {
                sent += 1;
            }
        }
        if who_add != saved_who_add {
            if self.queue_community_key(
                set_permissions_key(community_id),
                td::set_community_permissions(
                    community_id,
                    td::CommunityPermissions::communityPermissions {
                        can_edit_chat_list: who_add,
                    },
                )
                .into(),
            ) {
                sent += 1;
            }
        }
        if let Some(path) = picked_photo {
            if self.queue_community_key(
                set_photo_key(community_id),
                td::set_community_photo(community_id)
                    .photo(td::InputChatPhoto::inputChatPhotoStatic {
                        photo: td::InputFile::inputFileLocal {
                            path: path.display().to_string(),
                        },
                    })
                    .into(),
            ) {
                sent += 1;
            }
        }
        if sent == 0 {
            crate::ui::components::toast::info("own.community.no_changes");
            return;
        }
        with_ui(|state| {
            state.saving = true;
            state.save_failed = false;
            state.save_pending = sent;
            state.settings.error = None;
        });
    }

    /// 删除社区（owner 才有入口；TDLib 侧需要 owner 权限，失败由错误分支 toast）。
    fn delete_community(&mut self) {
        let community_id = with_ui(|state| state.community_id);
        if community_id <= 0 {
            return;
        }
        with_ui(|state| {
            state.saving = true;
        });
        if !self.queue_community_key(
            delete_key(community_id),
            td::delete_community(community_id).into(),
        ) {
            with_ui(|state| {
                state.saving = false;
            });
            crate::ui::components::toast::error("own.community.delete_request_failed");
        }
    }
}

// ── 请求规划 ────────────────────────────────────────────────

/// 规划本帧要发的请求：full info → 逐聊天 getChat → 逐聊天 getSupergroup。
///
/// 全部按「缓存里没有 + 不在飞」判断，同一份数据不会重复请求。
fn plan_community_requests(state: &mut CommunityUiState) -> Vec<CommunityRequest> {
    let mut out = Vec::new();
    if !state.detail.open {
        return out;
    }
    let community_id = state.community_id;
    if community_id <= 0 {
        return out;
    }
    let Some(full) = community::full(community_id) else {
        let key = full_key(community_id);
        if !state.pending.contains(&key) {
            out.push(CommunityRequest::FullInfo(community_id));
        }
        return out;
    };
    for chat in &full.chats {
        let chat_id = chat.chat_id;
        match state.rows.get(&chat_id) {
            None => {
                let key = chat_key(community_id, chat_id);
                if !state.pending.contains(&key) {
                    out.push(CommunityRequest::Chat {
                        community_id,
                        chat_id,
                    });
                }
            }
            Some(row) => {
                if row.supergroup_id > 0 && !row.joined_known {
                    let key = supergroup_key(community_id, chat_id);
                    if !state.pending.contains(&key) {
                        out.push(CommunityRequest::Supergroup {
                            community_id,
                            chat_id,
                            supergroup_id: row.supergroup_id,
                        });
                    }
                }
            }
        }
    }
    out
}

/// 逐聊天行是否还有请求在飞（决定弹窗显示骨架还是空态）。
fn chats_in_flight(state: &CommunityUiState, community_id: i64) -> bool {
    let prefix = format!("community:chat:{community_id}:");
    state
        .pending
        .iter()
        .any(|key| key.starts_with(prefix.as_str()))
}

/// full info 的聊天顺序同步给 UI 状态（后续 update 增删聊天时按新顺序重排）。
fn refresh_chat_order(state: &mut CommunityUiState) {
    let Some(full) = community::full(state.community_id) else {
        return;
    };
    let order: Vec<i64> = full.chats.iter().map(|chat| chat.chat_id).collect();
    if order != state.chat_order {
        state.chat_order = order;
    }
}

// ── 弹窗数据组装 ────────────────────────────────────────────

fn detail_data(state: &CommunityUiState) -> CommunityDetailData {
    let community_id = state.community_id;
    let display = community::display(community_id);
    let info = community::info(community_id);
    let fallback = crate::i18n::tr_owned("own.community.title");
    let name = display
        .as_ref()
        .map(|display| display.name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or(fallback);
    let accent = display
        .as_ref()
        .map(|display| display.accent)
        .unwrap_or_else(|| community_id.rem_euclid(8) as u8);
    let rows: Vec<CommunityChatRowData> = state
        .chat_order
        .iter()
        .filter_map(|chat_id| state.rows.get(chat_id))
        .map(row_data)
        .collect();
    CommunityDetailData {
        community_id,
        name,
        accent,
        photo: display.as_ref().and_then(|display| display.photo.clone()),
        is_admin: info
            .as_ref()
            .map(|info| info.status.is_admin())
            .unwrap_or(false),
        // full info 还没到 / 第一页聊天行还在飞时都显示骨架，不要先闪一帧「0 个聊天」空态。
        loading: community::full(community_id).is_none()
            || (rows.is_empty() && chats_in_flight(state, community_id)),
        rows,
    }
}

fn settings_data(state: &CommunityUiState) -> CommunitySettingsData {
    let community_id = state.community_id;
    let display = community::display(community_id);
    let info = community::info(community_id);
    let full = community::full(community_id);
    let fallback = crate::i18n::tr_owned("own.community.title");
    let name = display
        .as_ref()
        .map(|display| display.name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or(fallback);
    let accent = display
        .as_ref()
        .map(|display| display.accent)
        .unwrap_or_else(|| community_id.rem_euclid(8) as u8);
    let rows: Vec<CommunityChatRowData> = state
        .chat_order
        .iter()
        .filter_map(|chat_id| state.rows.get(chat_id))
        .map(row_data)
        .collect();
    // 先算加载态再 move rows（结构体字面量里 rows 在前、loading_chats 在后）。
    let loading_chats = full.is_none() || (rows.is_empty() && chats_in_flight(state, community_id));
    CommunitySettingsData {
        community_id,
        name,
        accent,
        photo: display.as_ref().and_then(|display| display.photo.clone()),
        is_owner: info
            .as_ref()
            .map(|info| info.status.is_owner())
            .unwrap_or(false),
        can_edit_chat_list: info
            .as_ref()
            .map(|info| info.permissions.can_edit_chat_list)
            .unwrap_or(false),
        administrator_count: full
            .as_ref()
            .map(|full| full.administrator_count)
            .unwrap_or(0),
        add_chat_request_count: full
            .as_ref()
            .map(|full| full.add_chat_request_count)
            .unwrap_or(0),
        banned_count: full.as_ref().map(|full| full.banned_count).unwrap_or(0),
        rows,
        loading_chats,
        saving: state.saving,
        photo_preview: state.photo_preview.clone(),
    }
}

fn row_data(row: &ChatRow) -> CommunityChatRowData {
    CommunityChatRowData {
        chat_id: row.chat_id,
        title: row.title.clone(),
        accent: row.accent,
        photo: row.photo.clone(),
        preview: row.preview.clone(),
        time: row.time.clone(),
        type_label: row.type_label.clone(),
        hidden: row.hidden,
        joined: row.joined,
    }
}

// ── getChat / getSupergroup 解析 ────────────────────────────

/// 由 `getChat` 回包组装一行（标题 / 头像 / 最后一条消息预览 / 类型徽标）。
fn row_from_chat_json(community_id: i64, chat_id: i64, update: &Value) -> Option<ChatRow> {
    // 当前 TDLib 直接返回平铺的 chat；旧封装可能再包一层 chat。
    let chat = update
        .get("chat")
        .filter(|chat| chat.get("@type").and_then(Value::as_str) == Some("chat"))
        .unwrap_or(update);
    if chat.get("@type").and_then(Value::as_str) != Some("chat") {
        return None;
    }
    let item = crate::store::models::chat_from_json(chat)?;
    let hidden = community::full(community_id)
        .and_then(|full| {
            full.chats
                .iter()
                .find(|entry| entry.chat_id == item.id)
                .map(|entry| entry.is_hidden)
        })
        .unwrap_or(false);
    // 机器人 / 私聊天然在会话列表里，不需要再查成员身份。
    let joined_known = !matches!(item.kind, ChatKind::Group | ChatKind::Channel);
    Some(ChatRow {
        chat_id: if item.id != 0 { item.id } else { chat_id },
        title: item.title,
        accent: item.accent,
        photo: item.photo,
        preview: item.last_message,
        time: item.time_text,
        type_label: chat_type_label(item.kind),
        hidden,
        joined: joined_known,
        joined_known,
        supergroup_id: item.supergroup_id.unwrap_or(0),
    })
}

/// 聊天类型徽标文案。
fn chat_type_label(kind: ChatKind) -> String {
    match kind {
        ChatKind::Channel => crate::i18n::tr_owned("FilterChannels"),
        ChatKind::Group => crate::i18n::tr_owned("FilterGroups"),
        ChatKind::Bot => crate::i18n::tr_owned("ChannelBots"),
        _ => crate::i18n::tr_owned("FilterGroups"),
    }
}

/// `getSupergroup` 回包里的成员身份：返回 (是否已加入, 身份是否已知)。
///
/// 创建者 / 管理员 / 成员算已加入；
/// 受限成员看 `is_member`；已退出 / 被封禁不算。
fn supergroup_membership(supergroup: &Value) -> (bool, bool) {
    let Some(status) = supergroup.get("status") else {
        return (false, false);
    };
    match status.get("@type").and_then(Value::as_str) {
        Some("chatMemberStatusCreator")
        | Some("chatMemberStatusAdministrator")
        | Some("chatMemberStatusMember") => (true, true),
        Some("chatMemberStatusRestricted") => (
            status
                .get("is_member")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            true,
        ),
        Some("chatMemberStatusLeft") | Some("chatMemberStatusBanned") => (false, true),
        _ => (false, false),
    }
}
