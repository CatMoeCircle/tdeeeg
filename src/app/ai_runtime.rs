//! App 侧的 AI 运行时：与后台 AI 引擎线程的通道、活动条状态、审核、宿主调用。
//!
//! 引擎（src/ai/engine.rs）跑 agent 循环；本文件只做三件事：
//! 1. 发起一轮 / 停止一轮；
//! 2. 每帧 drain 引擎事件与宿主请求（快照 / TDLib / 审核 / 落盘），把结果回送；
//! 3. 给消息页提供活动条数据、给设置页提供会话数据。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::ai::engine::{self, TurnConfig, TurnPermissions};
use crate::ai::host::{
    AiEvent, AiUserInsert, EntryPatch, HostCall, HostRequest, HostResult, SnapshotKind,
};
use crate::ai::mcp;
use crate::ai::protocol::RemoteModel;
use crate::ai::secrets::McpSecrets;
use crate::ai::store::{now_ms, AiTurnSnapshot, ConversationStore};
use crate::ai::tools;
use crate::settings::ai::{AiExtra, AiModelEntry, AiProviderEntry};
use crate::store::models::{ChatKind, MessageView};
use crate::ui::components::ai_input::PromptSend;
use crate::ui::components::toast;
use eframe::egui;

use super::App;

/// 一轮 AI 的实时状态（按 chat 隔离，同一聊天同时只有一轮）。
pub(crate) struct AiTurnView {
    pub conversation_id: String,
    pub entries: Vec<crate::ai::host::AiActivityEntry>,
    pub approval: Option<AiApprovalView>,
    pub busy: bool,
    pub error: Option<String>,
    pub finished_at: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct AiApprovalView {
    pub title: String,
    pub reason: String,
}

impl Default for AiTurnView {
    fn default() -> Self {
        Self {
            conversation_id: String::new(),
            entries: Vec::new(),
            approval: None,
            busy: false,
            error: None,
            finished_at: 0.0,
        }
    }
}

/// 模型运行中用户插话的一条队列项：记录发送参数，step 结束后由引擎取走。
#[derive(Debug, Clone)]
struct AiQueuedInsert {
    chat_id: i64,
    payload: PromptSend,
    quote: Option<(i64, i64)>,
}

/// 技能导入的统一反馈（桌面文件选择器与 Android SAF 共用）。
fn report_skill_import(imported: usize, skipped: usize) {
    if imported == 0 && skipped == 0 {
        return;
    }
    if imported == 0 {
        toast::warning(crate::i18n::tr_owned(
            "own.settings-misc.no_importable_md_skill_files_were_selected",
        ));
    } else if skipped > 0 {
        toast::success(crate::i18n::tr_fmt(
            "own.settings-misc.imported_skill_files_skipped",
            &[imported.to_string(), skipped.to_string()],
        ));
    } else {
        toast::success(crate::i18n::tr_fmt(
            "own.settings-misc.imported_skill_files",
            &[imported.to_string()],
        ));
    }
}

/// 待回应的宿主调用（TDLib 回包 / 用户审核）。
struct PendingHost {
    reply: Sender<HostResult>,
    deadline: Option<Instant>,
}

/// 正在进行的「连接测试」：后台线程 GET 供应商模型列表，回包写回同名供应商。
struct ProviderProbe {
    name: String,
    rx: Receiver<Result<Vec<RemoteModel>, String>>,
}

/// 正在进行的 MCP 服务器「测试连接」：后台连接并 tools/list，结果写回同名服务器。
struct McpProbe {
    name: String,
    rx: Receiver<Result<Vec<mcp::McpTool>, String>>,
}

/// 「全部翻译」：单个聊天的源语言探测缓存（仅本次运行有效）。
#[derive(Debug, Default, Clone)]
pub(crate) struct ChatLanguageProbe {
    /// 上次探测所用样本的 hash；只有样本变化才重试未识别的聊天。
    pub(crate) sample: u64,
    /// 达到阈值后识别出的语言码；None = 尚未识别（语言门控保持关闭）。
    pub(crate) language: Option<String>,
}

/// AI 运行时状态（App 字段 `ai`）。
pub(crate) struct AiUi {
    pub store: ConversationStore,
    store_account: String,
    pub turns: HashMap<i64, AiTurnView>,
    /// 本轮运行期间用户插入的消息（引擎每个 step 结束通过 TakeUserInserts 取走）
    queued_inserts: Vec<AiQueuedInsert>,
    host_rx: Option<Receiver<HostCall>>,
    host_tx: Option<Sender<HostResult>>,
    events_rx: Option<Receiver<AiEvent>>,
    join: Option<std::thread::JoinHandle<()>>,
    cancel: Option<Arc<AtomicBool>>,
    pending_host: HashMap<u64, PendingHost>,
    pending_td: HashMap<String, u64>,
    /// 宿主 TDLib 回包标识的轮次代际：旧轮次的迟到回包不得匹配到新一轮同 id 请求。
    host_epoch: u64,
    approval_host_id: Option<u64>,
    /// 后台翻译请求回包（chat_id, message_id, 提供方, 结果）
    translate_rx: Option<Receiver<(i64, i64, crate::translate::Provider, Result<String, String>)>>,
    /// 「使用 AI 校准」请求回包（chat_id, message_id, 结果）
    calibrate_rx: Option<Receiver<(i64, i64, Result<String, String>)>>,
    /// 全部翻译：待翻队列 / 已发请求 / AI 回包
    pub(crate) auto_tr_queue: Vec<(i64, i64, String)>,
    pub(crate) auto_tr_pending: HashSet<(i64, i64)>,
    pub(crate) auto_tr_rx:
        Option<Receiver<(i64, i64, crate::translate::Provider, Result<String, String>)>>,
    pub(crate) auto_tr_last: f64,
    /// 语言门控缓存：target + text -> 是否翻译
    pub(crate) auto_gate_cache: HashMap<String, bool>,
    /// 全部翻译：每个会话当前识别出的源语言；会话的翻译栏 / 自动翻译都要过它。
    pub(crate) chat_language: HashMap<i64, ChatLanguageProbe>,
    /// 翻译栏「更多」菜单展开的会话（None = 关闭）。
    pub(crate) chat_translate_menu_open: Option<i64>,
    /// 截图调试：示例译文只灌一次（只有 debug 构建编译这个字段，见 H8）。
    #[cfg(debug_assertions)]
    pub(crate) translate_debug_seeded: bool,
    /// 连接测试（获取模型列表）回包
    provider_probe: Option<ProviderProbe>,
    /// MCP 服务器连接测试回包
    mcp_probe: Option<McpProbe>,
    /// 正在跑的一轮风格总结 / 上下文压缩：等 getChatHistory 回包
    history_job: Option<AiHistoryJob>,
    /// 风格总结 / 压缩的模型回包
    job_rx: Option<Receiver<(AiJobKind, String, Result<String, String>)>>,
    history_seq: u64,
    active_chat: i64,
    last_persist: Instant,
    /// 账号级 AI 密钥（MCP 令牌 / 环境变量 / 请求头）。
    secrets: crate::ai::secrets::SecretsStore,
    /// 应用级 AI 密钥（供应商 Key / 联网搜索 Key）；切换账号不重载、不覆盖。
    app_secrets: crate::ai::secrets::SecretsStore,
    last_secrets_sync: Instant,
}

impl Default for AiUi {
    fn default() -> Self {
        Self {
            store: ConversationStore::empty(),
            store_account: String::new(),
            turns: HashMap::new(),
            queued_inserts: Vec::new(),
            host_rx: None,
            host_tx: None,
            events_rx: None,
            join: None,
            cancel: None,
            pending_host: HashMap::new(),
            pending_td: HashMap::new(),
            host_epoch: 0,
            approval_host_id: None,
            translate_rx: None,
            calibrate_rx: None,
            auto_tr_queue: Vec::new(),
            auto_tr_pending: HashSet::new(),
            auto_tr_rx: None,
            auto_tr_last: 0.0,
            auto_gate_cache: HashMap::new(),
            chat_language: HashMap::new(),
            chat_translate_menu_open: None,
            #[cfg(debug_assertions)]
            translate_debug_seeded: false,
            provider_probe: None,
            mcp_probe: None,
            history_job: None,
            job_rx: None,
            history_seq: 0,
            active_chat: 0,
            last_persist: Instant::now(),
            secrets: crate::ai::secrets::SecretsStore::empty(),
            app_secrets: crate::ai::secrets::SecretsStore::empty(),
            last_secrets_sync: Instant::now(),
        }
    }
}

impl AiUi {
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前聊天是否有轮次在跑。
    pub fn busy(&self, chat_id: i64) -> bool {
        self.turns
            .get(&chat_id)
            .map(|turn| turn.busy)
            .unwrap_or(false)
    }

    pub fn any_busy(&self) -> bool {
        self.turns.values().any(|turn| turn.busy)
    }

    pub fn turn(&self, chat_id: i64) -> Option<&AiTurnView> {
        self.turns.get(&chat_id)
    }

    pub(crate) fn turn_mut(&mut self, chat_id: i64) -> &mut AiTurnView {
        self.turns
            .entry(chat_id)
            .or_insert_with(AiTurnView::default)
    }

    /// 自己的 user id（给工具层 / prompt 用）。
    fn pending_reply(&mut self, id: u64, result: HostResult) {
        if let Some(pending) = self.pending_host.remove(&id) {
            let _ = pending.reply.send(result);
        }
    }
}

impl App {
    /// 账户切换后重建会话库（数据按账户目录分开）。
    pub(crate) fn ai_ensure_store(&mut self) {
        let account = self.accounts.active_id().to_string();
        if self.ai.store_account == account && !account.is_empty() {
            return;
        }
        let dir = self.accounts.active_dir().join("ai");
        self.ai.store = ConversationStore::open(&dir);
        self.ai.secrets = crate::ai::secrets::SecretsStore::open(&dir);
        // 供应商 Key / 搜索 Key 跟随应用：从 <数据目录>/ai/secrets.json 读取，
        // 切换账号后仍使用同一套 token 供应商配置。
        self.ai.app_secrets = crate::ai::secrets::SecretsStore::open_global(&self.data_dir);
        // settings.json 里的 Key 是 skip 的；这里必须覆盖而不是「空才填」，
        // 否则清理提供商 / 改 Key 后内存还会残留旧值。
        for provider in &mut self.settings.ai_extra.providers {
            provider.api_key = self
                .ai
                .app_secrets
                .provider_key(&provider.name)
                .unwrap_or_default()
                .to_string();
        }
        self.settings.ai_extra.search_key_draft = self
            .ai
            .app_secrets
            .search_key()
            .unwrap_or_default()
            .to_string();
        self.settings.ai_extra.search_key_saved =
            !self.settings.ai_extra.search_key_draft.trim().is_empty();
        // MCP 的令牌 / 环境变量 / 请求头值只在 secrets.json 里；启动或切账户后回填到
        // settings 的内存字段（#[serde(skip)]），设置页和运行时都从内存读。
        for server in &mut self.settings.ai_extra.mcp_servers {
            let secrets = self
                .ai
                .secrets
                .mcp(&server.name)
                .cloned()
                .unwrap_or_default();
            server.token = secrets.token;
            for row in &mut server.env {
                row.value = secrets.env.get(&row.key).cloned().unwrap_or_default();
            }
            for row in &mut server.headers {
                row.value = secrets.headers.get(&row.key).cloned().unwrap_or_default();
            }
        }
        self.ai.store_account = account;
        self.ai.turns.clear();
        self.ai.queued_inserts.clear();
    }

    /// 扫描 `<数据目录>/skills` 下的技能 Markdown，节流到每秒一次；`force` 立即扫。
    pub(crate) fn ai_refresh_settings_skills(&mut self, force: bool) {
        let dir = self.data_dir.join("skills");
        let dir_text = dir.to_string_lossy().into_owned();
        let now = Instant::now();
        {
            let extra = &mut self.settings.ai_extra;
            let fresh = !force
                && extra.skills_dir == dir_text
                && extra
                    .skills_checked_at
                    .map(|at| now.duration_since(at) < Duration::from_secs(1))
                    .unwrap_or(false);
            if fresh {
                return;
            }
            extra.skills_dir = dir_text;
            extra.skills = crate::ai::skills::scan_dir(&dir);
            extra.skills_checked_at = Some(now);
            let names: HashSet<String> = extra.skills.iter().map(|s| s.name.clone()).collect();
            extra.skills_disabled.retain(|name| names.contains(name));
        }
    }

    /// 取本轮可用的 provider / model 配置（设置里的供应商条目）。
    fn ai_resolve_model(
        &self,
        payload: &PromptSend,
    ) -> Result<(AiProviderEntry, AiModelEntry), String> {
        let extra = &self.settings.ai_extra;
        let provider = extra
            .providers
            .iter()
            .find(|provider| {
                provider.name == payload.provider
                    || crate::i18n::tr_owned(&provider.name) == payload.provider
            })
            .or_else(|| extra.providers.get(extra.selected_provider))
            .cloned()
            .ok_or_else(|| "未配置 AI 供应商：请先在设置 → AI 里添加供应商和模型".to_string())?;
        let model = provider
            .models
            .iter()
            .find(|model| model.id == payload.model)
            .or_else(|| {
                provider.models.iter().find(|model| {
                    !model.name.trim().is_empty() && model.name.trim() == payload.model
                })
            })
            .cloned()
            .ok_or_else(|| {
                crate::i18n::tr_fmt(
                    "own.appdata.model_is_not_in_the_model_list_of_provider",
                    &[payload.model.clone(), provider.name.clone()],
                )
            })?;
        if provider.endpoint.trim().is_empty() {
            return Err("own.appdata.endpoint_is_empty".to_string());
        }
        if model.id.trim().is_empty() {
            return Err("own.appdata.model_id_is_empty".to_string());
        }
        if provider.api_key.trim().is_empty() {
            return Err(
                "own.appdata.no_api_key_saved_fill_it_in_under_settings_ai_provider".to_string(),
            );
        }
        Ok((provider, model))
    }

    /// 当前聊天可用的工具名（设置里关掉的不发； enabledTools 的等价实现）。
    fn ai_enabled_tools(
        &self,
        extra: &AiExtra,
        model: &AiModelEntry,
        client_search: bool,
    ) -> Vec<String> {
        let sees_images = model.modality & 2 != 0;
        let mut names = Vec::new();
        for meta in tools::all_tools() {
            let enabled = extra
                .tools
                .iter()
                .find(|item| item.name == meta.name)
                .map(|item| item.enabled)
                .unwrap_or(true);
            if !enabled {
                continue;
            }
            if meta.name == "web_search" && !client_search {
                continue;
            }
            if meta.name == "read_image" && !sees_images {
                continue;
            }
            if meta.name == "load_skill"
                && !extra
                    .skills
                    .iter()
                    .any(|skill| !extra.skills_disabled.iter().any(|name| name == &skill.name))
            {
                continue;
            }
            names.push(meta.name.to_string());
        }
        names
    }

    /// 从 AI 输入框的发送动作发起一轮。
    pub(crate) fn ai_start_turn(&mut self, payload: PromptSend) -> bool {
        let chat_id = match self.selected_chat {
            Some(chat_id) if chat_id != 0 => chat_id,
            _ => {
                toast::warning("请先打开一个会话");
                return false;
            }
        };
        self.ai_start_turn_in_chat(chat_id, payload)
    }

    /// 启动一轮；同一聊天正忙时改为把 payload 排进「运行中插话」队列，当前 step 结束后生效。
    fn ai_start_turn_in_chat(&mut self, chat_id: i64, payload: PromptSend) -> bool {
        if self.ai.busy(chat_id) {
            return self.ai_queue_insert(chat_id, payload);
        }
        if self.ai.any_busy() {
            // 原生版只有一条引擎通道（每聊天一个 Promise）：别的聊天在跑时先不并发。
            toast::warning("还有一轮 AI 在进行，请等它结束");
            return false;
        }
        let (provider, model) = match self.ai_resolve_model(&payload) {
            Ok(pair) => pair,
            Err(message) => {
                toast::error(message);
                return false;
            }
        };
        self.ai_ensure_store();
        let first_text: String = payload.text.chars().take(24).collect::<String>();
        let conversation_id = self.ai.store.ensure_active(chat_id, &first_text);
        let conversation_title = self
            .ai
            .store
            .find(chat_id, &conversation_id)
            .map(|c| c.title.clone())
            .unwrap_or(first_text);

        self.ai_refresh_settings_skills(true);
        let extra = self.settings.ai_extra.clone();
        let mcp_servers: Vec<mcp::McpServerConfig> = extra
            .mcp_servers
            .iter()
            .filter(|server| server.enabled)
            .filter_map(|server| match mcp::config_from_server(server) {
                Ok(config) => Some(config),
                Err(error) => {
                    eprintln!("[ai] MCP 服务器 {} 配置无效：{error}", server.name);
                    toast::error(format!("MCP 服务器 {} 配置无效：{}", server.name, error));
                    None
                }
            })
            .collect();
        let skills: Vec<crate::ai::skills::SkillConfig> = extra
            .skills
            .iter()
            .filter(|skill| !extra.skills_disabled.iter().any(|name| name == &skill.name))
            .map(crate::ai::skills::SkillInfo::config)
            .collect();
        // 搜索工具总开关（设置 → AI 助手 → 工具 → 搜索工具）：关掉后既不列 web_search，
        // 也不允许供应商侧托管搜索，避免「关了还在搜」。
        let search_on = extra.search_enabled;
        let client_search = search_on
            && (!extra.search_endpoint.trim().is_empty()
                || provider.endpoint.contains("deepseek.com"));
        let format = provider.format;
        // OpenAI Responses 的 web_search 是协议级工具；自建 / 第三方 Responses 网关
        // （例如本机 magpie）也实现了它。不能再只认 api.openai.com，否则用户开了搜索、
        // 选了 Responses 网关也会被静默去掉工具。
        let hosted_web_search = search_on && (format == 2 || format == 1);
        let enabled = self.ai_enabled_tools(&extra, &model, client_search || hosted_web_search);
        let effort = {
            let value = payload.effort_value.trim();
            if value.is_empty()
                || value.eq_ignore_ascii_case("none")
                || value.eq_ignore_ascii_case("off")
            {
                None
            } else {
                Some(value.to_string())
            }
        };
        let quote = self
            .chat_actions
            .composer
            .reply_to
            .map(|message_id| (chat_id, message_id));
        let thread = self.ai_thread_ref(chat_id);
        let perms = self.ai_turn_permissions(chat_id);
        let skip_approval: Vec<String> = extra
            .tools
            .iter()
            .filter(|item| item.skip_approval)
            .map(|item| item.name.clone())
            .collect();
        let title = conversation_title.clone();
        let cfg = TurnConfig {
            account: self.ai.store_account.clone(),
            chat_id,
            conversation_id: conversation_id.clone(),
            conversation_title: title,
            text: payload.text.clone(),
            images: payload.attachments.clone(),
            quote,
            command: payload.command.clone(),
            thread,
            perms,
            endpoint: provider.endpoint.trim().trim_end_matches('/').to_string(),
            format,
            api_key: provider.api_key.clone(),
            headers: provider.headers.clone(),
            model: model.id.clone(),
            effort,
            max_output: Some(model.max_output).filter(|value| *value > 0),
            context_length: model.context_length as u64,
            sees_images: model.modality & 2 != 0,
            tools: enabled,
            compress_context_prompt: extra.compress_context_prompt.clone(),
            mcp_servers,
            skills,
            hosted_web_search,
            client_search,
            search_endpoint: extra.search_endpoint.trim().to_string(),
            search_model: extra.search_model.trim().to_string(),
            search_key: if extra.search_key_draft.trim().is_empty() {
                None
            } else {
                Some(extra.search_key_draft.clone())
            },
            approval_policy: "ask".to_string(),
            skip_approval,
        };

        let (call_tx, call_rx) = std::sync::mpsc::channel();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (events_rx, join) = engine::spawn_turn(cfg, call_tx, result_rx, cancel.clone());
        self.ai.host_rx = Some(call_rx);
        self.ai.host_tx = Some(result_tx);
        self.ai.events_rx = Some(events_rx);
        self.ai.join = Some(join);
        self.ai.cancel = Some(cancel);
        self.ai.active_chat = chat_id;
        self.ai.host_epoch = self.ai.host_epoch.wrapping_add(1);
        // 引用目标已被这一轮消费：不清理会让后续每次 AI 请求都继续引用同一条消息。
        self.chat_actions.composer.reply_to = None;
        self.chat_actions.composer.reply_quote = None;
        self.chat_actions.composer.reply_poll_option = None;
        let turn = self.ai.turn_mut(chat_id);
        turn.conversation_id = conversation_id;
        // 不要清空 entries：活动条展示的是整段会话（历史铺回 + 逐轮追加）；清掉会让上一轮
        // 内容在新一轮开始后消失，直到从 history 重新铺回。换会话 / 新建会话时由
        // ai_load_conversation_activity 替换。
        turn.approval = None;
        turn.busy = true;
        turn.error = None;
        turn.finished_at = 0.0;
        self.ai.last_persist = Instant::now();
        true
    }

    /// 排进运行中插话队列：等当前 step 结束，引擎会把它追加成一条 user 消息。
    fn ai_queue_insert(&mut self, chat_id: i64, payload: PromptSend) -> bool {
        let quote = self
            .chat_actions
            .composer
            .reply_to
            .map(|message_id| (chat_id, message_id));
        self.chat_actions.composer.reply_to = None;
        self.chat_actions.composer.reply_quote = None;
        self.chat_actions.composer.reply_poll_option = None;
        self.ai.queued_inserts.push(AiQueuedInsert {
            chat_id,
            payload,
            quote,
        });
        toast::info("已插话：当前步骤结束后进入本轮");
        true
    }

    /// 停止当前轮。
    pub(crate) fn ai_cancel(&mut self) {
        if let Some(cancel) = &self.ai.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        let chat_id = self.ai.active_chat;
        if let Some(turn) = self.ai.turns.get_mut(&chat_id) {
            turn.approval = None;
        }
    }

    /// 当前聊天是否显示活动条（有内容 / 有待审核 / 正在跑）。
    pub(crate) fn ai_strip_visible(&self, chat_id: i64) -> bool {
        self.ai
            .turn(chat_id)
            .map(|turn| turn.busy || turn.approval.is_some() || !turn.entries.is_empty())
            .unwrap_or(false)
    }
}
impl App {
    /// 把运行时会话库映射到设置页的数据结构（设置页只读 settings.ai_extra）。
    pub(crate) fn ai_refresh_settings_conversations(&mut self) {
        let list = self.ai.store.list_all();
        self.settings.ai_extra.conversations = list
            .iter()
            .map(|conversation| crate::settings::ai::AiConversationEntry {
                chat_id: conversation.chat_id,
                id: conversation.id.clone(),
                chat: self
                    .chats
                    .get(conversation.chat_id)
                    .map(|chat| chat.title.clone())
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| format!("#{}", conversation.chat_id)),
                title: conversation.title.clone(),
                updated: relative_time(conversation.updated_at),
                requests: conversation.usage.requests as u32,
                current: conversation.active,
            })
            .collect();
    }

    /// 每帧调用：drain 引擎事件与宿主请求、处理超时、节流落盘中断现场。
    pub(crate) fn pump_ai(&mut self, ctx: &egui::Context) {
        if self.ai.store_account.is_empty() {
            self.ai_ensure_store();
        }
        #[cfg(target_os = "android")]
        self.ai_poll_skill_import();
        let mut repaint = false;
        let mut events: Vec<AiEvent> = Vec::new();
        if let Some(rx) = &self.ai.events_rx {
            for event in rx.try_iter().take(256) {
                events.push(event);
            }
        }
        for event in events {
            self.ai_apply_event(event);
            repaint = true;
        }
        let mut calls: Vec<HostCall> = Vec::new();
        if let Some(rx) = &self.ai.host_rx {
            for call in rx.try_iter().take(64) {
                calls.push(call);
            }
        }
        for call in calls {
            self.ai_handle_host_call(call);
            repaint = true;
        }
        self.ai_reap_host_timeouts();
        if let Some(rx) = &self.ai.translate_rx {
            match rx.try_recv() {
                Ok((chat_id, message_id, provider, Ok(text))) => {
                    self.ai.translate_rx = None;
                    self.finish_message_translation(chat_id, message_id, text, provider);
                }
                Ok((_, message_id, _, Err(error))) => {
                    self.ai.translate_rx = None;
                    // 技术细节只进日志，界面走本地化失败文案。
                    crate::ui::pages::message::translation::note_failure(message_id);
                    eprintln!("[translate] background translate failed: {error}");
                    toast::error(crate::i18n::tr(
                        "TranslationFailedAlert2",
                        "翻译失败，请稍后重试",
                    ));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.ai.translate_rx = None,
            }
        }
        if let Some(rx) = &self.ai.calibrate_rx {
            match rx.try_recv() {
                Ok((chat_id, message_id, Ok(text))) => {
                    self.ai.calibrate_rx = None;
                    self.finish_ai_calibration(chat_id, message_id, text);
                }
                Ok((_, message_id, Err(error))) => {
                    self.ai.calibrate_rx = None;
                    self.fail_message_translation(message_id, format!("AI 校准失败: {error}"));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.ai.calibrate_rx = None,
            }
        }
        if self.ai.any_busy() && self.ai.last_persist.elapsed() >= Duration::from_millis(800) {
            self.ai.last_persist = Instant::now();
            let chat_id = self.ai.active_chat;
            self.ai_persist_turn(chat_id);
        }
        if self.ai.any_busy() {
            // 引擎线程可能正卡在宿主调用上等这一帧；跑着的时候保持 20fps 轮询。
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        if self.ai.provider_probe.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if self.ai.mcp_probe.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
            let outcome = self
                .ai
                .mcp_probe
                .as_ref()
                .and_then(|probe| match probe.rx.try_recv() {
                    Ok(result) => Some((probe.name.clone(), result)),
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => Some((
                        probe.name.clone(),
                        Err("测试连接后台任务异常结束".to_string()),
                    )),
                });
            if let Some((name, result)) = outcome {
                self.ai.mcp_probe = None;
                self.ai_finish_mcp_probe(&name, result);
                repaint = true;
            }
        }
        let probe_outcome =
            self.ai
                .provider_probe
                .as_ref()
                .map(|probe| match probe.rx.try_recv() {
                    Ok(result) => Some(result),
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err(
                        "own.settings-misc.the_background_task_ended_unexpectedly".to_string(),
                    )),
                });
        if let Some(Some(result)) = probe_outcome {
            if let Some(probe) = self.ai.provider_probe.take() {
                match result {
                    Ok(models) => {
                        let count = models.len();
                        if let Some(provider) = self
                            .settings
                            .ai_extra
                            .providers
                            .iter_mut()
                            .find(|provider| provider.name == probe.name)
                        {
                            provider.test_state = 1;
                            provider.available_models = models;
                        }
                        toast::success(crate::i18n::tr_fmt(
                            "own.settings-misc.models_fetched",
                            &[count.to_string()],
                        ));
                    }
                    Err(error) => {
                        if let Some(provider) = self
                            .settings
                            .ai_extra
                            .providers
                            .iter_mut()
                            .find(|provider| provider.name == probe.name)
                        {
                            provider.test_state = 2;
                            provider.available_models.clear();
                        }
                        toast::error(crate::i18n::tr_fmt(
                            "own.settings-misc.connection_failed",
                            &[error],
                        ));
                    }
                }
            }
        }
        if let Some(rx) = &self.ai.job_rx {
            if let Ok((kind, title, result)) = rx.try_recv() {
                self.ai.job_rx = None;
                self.ai_apply_job_result(kind, &title, result);
            }
        }
        self.ai_auto_translate_poll();
        self.ai_auto_translate_tick(ctx);
        if self.ai.last_secrets_sync.elapsed() >= Duration::from_secs(1) {
            self.ai.last_secrets_sync = Instant::now();
            self.ai_sync_secrets();
        }
        if repaint {
            ctx.request_repaint();
        }
    }

    /// 把设置里用户刚填的供应商 / 搜索 Key 落进应用级 secrets.json（settings.json 不存 Key）。
    fn ai_sync_secrets(&mut self) {
        let mut changed = false;
        let mut keys = HashMap::new();
        for provider in &self.settings.ai_extra.providers {
            let name = provider.name.trim();
            let key = provider.api_key.trim();
            if !name.is_empty() && !key.is_empty() {
                keys.insert(name.to_string(), key.to_string());
            }
        }
        changed |= self.ai.app_secrets.replace_provider_keys(keys);
        // 搜索 Key 是显式「保存」动作：输入框清空不一定代表删除，不能每秒自动清掉旧 Key。
        let search = self.settings.ai_extra.search_key_draft.trim();
        if !search.is_empty() && self.ai.app_secrets.search_key() != Some(search) {
            changed |= self.ai.app_secrets.set_search_key(search);
        }
        if changed {
            self.ai.app_secrets.save();
        }
    }

    fn ai_apply_event(&mut self, event: AiEvent) {
        match event {
            AiEvent::EntryAdd(entry) => {
                let chat_id = self.ai.active_chat;
                let turn = self.ai.turn_mut(chat_id);
                turn.entries.push(entry);
            }
            AiEvent::EntryUpdate { id, patch } => {
                let chat_id = self.ai.active_chat;
                if let Some(turn) = self.ai.turns.get_mut(&chat_id) {
                    if let Some(entry) = turn.entries.iter_mut().find(|entry| entry.id == id) {
                        match patch {
                            EntryPatch::Text(text) => entry.text = text,
                            EntryPatch::TextDelta(delta) => entry.text.push_str(&delta),
                            EntryPatch::Input(input) => entry.input = Some(input),
                            EntryPatch::Output(output) => entry.output = Some(output),
                            EntryPatch::Status(status) => entry.status = status,
                            EntryPatch::ThoughtMs(ms) => entry.thought_ms = ms,
                        }
                    }
                }
            }
            AiEvent::EntriesRemove(ids) => {
                let chat_id = self.ai.active_chat;
                if let Some(turn) = self.ai.turns.get_mut(&chat_id) {
                    turn.entries.retain(|entry| !ids.contains(&entry.id));
                }
            }
            AiEvent::ApprovalShow { title, reason } => {
                let chat_id = self.ai.active_chat;
                let turn = self.ai.turn_mut(chat_id);
                turn.approval = Some(AiApprovalView { title, reason });
            }
            AiEvent::ApprovalHide => {
                let chat_id = self.ai.active_chat;
                if let Some(turn) = self.ai.turns.get_mut(&chat_id) {
                    turn.approval = None;
                }
            }
            AiEvent::Notify { level, text } => match level.as_str() {
                "error" => toast::error(text),
                "warning" => toast::warning(text),
                _ => toast::info(text),
            },
            AiEvent::Finished {
                chat_id,
                conversation_id,
                error,
                stopped,
            } => {
                self.ai_finish_turn(chat_id, conversation_id, error, stopped);
            }
        }
    }

    fn ai_finish_turn(
        &mut self,
        chat_id: i64,
        conversation_id: String,
        error: Option<String>,
        stopped: bool,
    ) {
        if let Some(turn) = self.ai.turns.get_mut(&chat_id) {
            if turn.conversation_id != conversation_id && !conversation_id.is_empty() {
                // 迟到的上一轮收尾：不动新状态。
            } else {
                turn.busy = false;
                turn.approval = None;
                turn.error = error.clone();
                turn.finished_at = self.clock;
            }
        }
        // 收尾后所有挂起的宿主调用都作废，别让引擎线程悬着。
        for (_, pending) in self.ai.pending_host.drain() {
            let _ = pending.reply.send(HostResult::Err {
                message: "本轮已结束".to_string(),
            });
        }
        self.ai.pending_td.clear();
        self.ai.host_rx = None;
        self.ai.host_tx = None;
        self.ai.events_rx = None;
        self.ai.cancel = None;
        if let Some(join) = self.ai.join.take() {
            let _ = join.join();
        }
        if error.is_some() || stopped {
            // 先按本轮 chat_id 落盘最终现场，再清 active_chat（否则查不到 turns）。
            self.ai_persist_turn(chat_id);
        } else {
            let _ = self.ai.store.clear_turn(chat_id);
        }
        self.ai.active_chat = 0;
        let clean_finish = error.is_none() && !stopped;
        match (error, stopped) {
            (Some(error), _) => {
                eprintln!("[ai] 本轮失败：{error}");
                // 供应商错误体可能很长：日志留全文，界面只显示前 300 字，避免 toast 撑满屏幕。
                let mut shown: String = error.chars().take(300).collect();
                if error.chars().count() > 300 {
                    shown.push('…');
                }
                toast::error(shown);
            }
            (None, false) => toast::success("own.appdata.i_finished_this_turn"),
            (None, true) => {}
        }
        self.ai_resume_queued_inserts(chat_id, clean_finish);
    }

    /// 一轮结束后处理没赶上门槛的「插话」：正常收尾且还在同一聊天时直接接着开一轮，
    /// 避免刚入队、引擎却已经过了最后 step 边界导致文字丢掉；出错 / 用户停止则按
    /// 停止语义丢弃队列（不然停止后又会自动起一轮）。
    fn ai_resume_queued_inserts(&mut self, chat_id: i64, clean_finish: bool) {
        if !self.ai.queued_inserts.iter().any(|q| q.chat_id == chat_id) {
            return;
        }
        if !clean_finish || self.selected_chat != Some(chat_id) {
            self.ai.queued_inserts.retain(|q| q.chat_id != chat_id);
            return;
        }
        let Some(index) = self
            .ai
            .queued_inserts
            .iter()
            .position(|q| q.chat_id == chat_id)
        else {
            return;
        };
        let queued = self.ai.queued_inserts.remove(index);
        if let Some((_, message_id)) = queued.quote {
            self.chat_actions.composer.reply_to = Some(message_id);
        }
        let payload = queued.payload.clone();
        if !self.ai_start_turn_in_chat(chat_id, queued.payload) {
            self.ai_input.restore_payload(payload);
        }
    }

    /// 活动条中断现场落盘（800ms 节流由调用方控制）。
    fn ai_persist_turn(&mut self, chat_id: i64) {
        let Some(turn) = self.ai.turns.get(&chat_id) else {
            return;
        };
        let entries = serde_json::to_value(&turn.entries).unwrap_or(Value::Array(Vec::new()));
        let snapshot = AiTurnSnapshot {
            conversation_id: turn.conversation_id.clone(),
            entries,
            busy: turn.busy,
            error: turn.error.clone().unwrap_or_default(),
            updated_at: now_ms(),
        };
        self.ai.store.save_turn(chat_id, snapshot);
    }

    /// 用户点了审核卡片的允许 / 拒绝。
    pub(crate) fn ai_settle_approval(&mut self, granted: bool, reason: &str) {
        let chat_id = self.ai.active_chat;
        if let Some(turn) = self.ai.turns.get_mut(&chat_id) {
            turn.approval = None;
        }
        let id = self.ai.approval_host_id.take();
        if let Some(id) = id {
            self.ai.pending_reply(
                id,
                HostResult::Approval {
                    granted,
                    reason: reason.to_string(),
                },
            );
        }
    }

    fn ai_handle_host_call(&mut self, call: HostCall) {
        let HostCall { id, request, reply } = call;
        match request {
            HostRequest::Tdlib {
                request,
                timeout_ms,
            } => {
                let extra = format!("aihost:{}:{id}", self.ai.host_epoch);
                let mut value = request;
                if let Value::Object(map) = &mut value {
                    map.insert("@extra".to_string(), Value::String(extra.clone()));
                }
                self.ai.pending_host.insert(
                    id,
                    PendingHost {
                        reply,
                        deadline: Some(
                            Instant::now()
                                + Duration::from_millis(if timeout_ms == 0 {
                                    30_000
                                } else {
                                    timeout_ms
                                }),
                        ),
                    },
                );
                self.ai.pending_td.insert(extra, id);
                if let Err(error) =
                    self.send_result(crate::tdlib::api::TdRequest::from_value(value))
                {
                    self.ai
                        .pending_reply(id, HostResult::Err { message: error });
                }
                return;
            }
            HostRequest::Snapshot { kind, arg } => {
                let value = self.ai_snapshot(kind, arg);
                let _ = reply.send(HostResult::Ok { value });
                return;
            }
            HostRequest::LoadHistory {
                chat_id,
                conversation_id,
            } => {
                self.ai_ensure_store();
                let history = self.ai.store.history(chat_id, &conversation_id);
                let value = serde_json::to_value(history).unwrap_or(Value::Array(Vec::new()));
                let _ = reply.send(HostResult::Ok { value });
                return;
            }
            HostRequest::SaveHistory {
                chat_id,
                conversation_id,
                messages,
            } => {
                let result = self
                    .ai
                    .store
                    .save_history(chat_id, &conversation_id, messages);
                let _ = reply.send(match result {
                    Ok(()) => HostResult::Ok { value: Value::Null },
                    Err(message) => HostResult::Err { message },
                });
                return;
            }
            HostRequest::EnsureConversation { chat_id, title } => {
                self.ai_ensure_store();
                let id = self.ai.store.ensure_active(chat_id, &title);
                let _ = reply.send(HostResult::Ok {
                    value: Value::String(id),
                });
                return;
            }
            HostRequest::RecordUsage {
                chat_id,
                conversation_id,
                usage,
                context_length,
            } => {
                self.ai
                    .store
                    .record_usage(chat_id, &conversation_id, &usage, context_length);
                let _ = reply.send(HostResult::Ok { value: Value::Null });
                return;
            }
            HostRequest::SetConversationTitle {
                chat_id,
                conversation_id,
                title,
            } => {
                let result = self.ai.store.rename(chat_id, &conversation_id, &title);
                let _ = reply.send(match result {
                    Ok(conversation) => HostResult::Ok {
                        value: serde_json::to_value(conversation).unwrap_or(Value::Null),
                    },
                    Err(message) => HostResult::Err { message },
                });
                return;
            }
            HostRequest::Approval {
                title,
                reason,
                risk,
            } => {
                let _ = risk;
                let chat_id = self.ai.active_chat;
                let turn = self.ai.turn_mut(chat_id);
                turn.approval = Some(AiApprovalView { title, reason });
                self.ai.pending_host.insert(
                    id,
                    PendingHost {
                        reply,
                        deadline: None,
                    },
                );
                self.ai.approval_host_id = Some(id);
                return;
            }
            HostRequest::SaveImage { bytes } => {
                let _ = reply.send(match self.ai_save_image(&bytes) {
                    Ok(path) => HostResult::Ok {
                        value: Value::String(path),
                    },
                    Err(message) => HostResult::Err { message },
                });
                return;
            }
            HostRequest::Notify { level, text } => {
                match level.as_str() {
                    "error" => toast::error(text),
                    "warning" => toast::warning(text),
                    _ => toast::info(text),
                }
                let _ = reply.send(HostResult::Ok { value: Value::Null });
                return;
            }
            HostRequest::SaveTurn {
                chat_id,
                conversation_id,
                entries,
                busy,
                error,
            } => {
                self.ai.store.save_turn(
                    chat_id,
                    AiTurnSnapshot {
                        conversation_id,
                        entries,
                        busy,
                        error,
                        updated_at: now_ms(),
                    },
                );
                let _ = reply.send(HostResult::Ok { value: Value::Null });
                return;
            }
            HostRequest::ClearTurn { chat_id } => {
                self.ai.store.clear_turn(chat_id);
                let _ = reply.send(HostResult::Ok { value: Value::Null });
                return;
            }
            HostRequest::TakeUserInserts { chat_id } => {
                let mut out = Vec::new();
                self.ai.queued_inserts.retain(|item| {
                    if item.chat_id == chat_id {
                        out.push(AiUserInsert {
                            text: item.payload.text.clone(),
                            images: item.payload.attachments.clone(),
                            quote: item.quote,
                            command: item.payload.command.clone(),
                        });
                        false
                    } else {
                        true
                    }
                });
                let _ = reply.send(HostResult::Ok {
                    value: serde_json::to_value(out).unwrap_or(Value::Null),
                });
                return;
            }
            HostRequest::DataDir => {
                let _ = reply.send(HostResult::Ok {
                    value: Value::String(self.data_dir.to_string_lossy().into_owned()),
                });
                return;
            }
        }
    }

    fn ai_reap_host_timeouts(&mut self) {
        let now = Instant::now();
        let expired: Vec<u64> = self
            .ai
            .pending_host
            .iter()
            .filter(|(_, pending)| {
                pending
                    .deadline
                    .map(|deadline| deadline <= now)
                    .unwrap_or(false)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            self.ai.pending_reply(
                id,
                HostResult::Err {
                    message: "own.appdata.dlib_request_timed_out".to_string(),
                },
            );
        }
        self.ai
            .pending_td
            .retain(|_, id| self.ai.pending_host.contains_key(id));
    }

    /// TDLib 回包（@extra = aihost:epoch:id）。
    pub(crate) fn ai_on_tdlib_response(&mut self, extra: &str, update: &Value) {
        let Some(rest) = extra.strip_prefix("aihost:") else {
            return;
        };
        let mut parts = rest.split(':');
        let (Some(epoch), Some(id)) = (parts.next(), parts.next()) else {
            return;
        };
        if parts.next().is_some() {
            return;
        }
        let (Ok(epoch), Ok(id)) = (epoch.parse::<u64>(), id.parse::<u64>()) else {
            return;
        };
        if epoch != self.ai.host_epoch {
            return;
        }
        self.ai.pending_td.remove(extra);
        let kind = update
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if kind == "error" {
            let message = update
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("own.appdata.dlib_request_failed")
                .to_string();
            let code = update.get("code").and_then(Value::as_i64).unwrap_or(0);
            self.ai.pending_reply(
                id,
                HostResult::Err {
                    message: format!("{message}（code {code}）"),
                },
            );
        } else {
            self.ai.pending_reply(
                id,
                HostResult::Ok {
                    value: update.clone(),
                },
            );
        }
    }

    fn ai_save_image(&self, bytes: &[u8]) -> Result<String, String> {
        if bytes.is_empty() {
            return Err("own.appdata.image_data_is_empty".to_string());
        }
        let dir = self.data_dir.join("ai_images");
        std::fs::create_dir_all(&dir).map_err(|error| format!("创建图片目录失败: {error}"))?;
        let path = dir.join(format!("ai_image_{}.jpg", now_ms()));
        std::fs::write(&path, bytes).map_err(|error| format!("写入图片失败: {error}"))?;
        Ok(path.to_string_lossy().into_owned())
    }
}
impl App {
    /// 从 App 的内存 / 界面取快照给工具层。
    fn ai_snapshot(&self, kind: SnapshotKind, arg: i64) -> Value {
        match kind {
            SnapshotKind::SelfUser => {
                let id = self.self_user_id.unwrap_or(0);
                let (name, username, _) = &self.profile;
                json!({
                    "user_id": id,
                    "name": name,
                    "username": username,
                })
            }
            SnapshotKind::ChatMeta => {
                let Some(chat) = self.chats.get(arg) else {
                    return json!({});
                };
                json!({
                    "chat_id": chat.id,
                    "title": chat.title,
                    "kind": match chat.kind {
                        ChatKind::Private => "private",
                        ChatKind::Group => "group",
                        ChatKind::Channel => "channel",
                        ChatKind::Bot => "bot",
                        ChatKind::Saved => "saved",
                        ChatKind::Secret => "secret",
                    },
                    "user_id": chat.user_id,
                    "supergroup_id": chat.supergroup_id,
                    "basic_group_id": chat.basic_group_id,
                    "is_forum": chat.is_forum,
                    "view_as_topics": chat.view_as_topics,
                    "is_channel": chat.supergroup_id.is_some() && matches!(chat.kind, ChatKind::Channel),
                    "unread_count": chat.unread,
                    "has_protected_content": chat.has_protected_content,
                })
            }
            SnapshotKind::UserMeta => {
                let Some(user) = self.users.get(&arg) else {
                    return Value::Null;
                };
                json!({
                    "user_id": user.id,
                    "name": user.display(),
                    "username": user.username,
                    "is_bot": user.is_bot,
                    "is_deleted": user.deleted,
                    "is_support": user.is_support,
                    "is_premium": user.is_premium,
                })
            }
            SnapshotKind::LoadedMessages => {
                let list: Vec<Value> = self
                    .messages
                    .iter()
                    .map(|message| self.ai_message_brief(message))
                    .collect();
                Value::Array(list)
            }
            SnapshotKind::VisibleMessages => {
                let mut ids: Vec<i64> = self.messages.iter().map(|message| message.id).collect();
                ids.sort_unstable();
                let keep = ids.len().saturating_sub(30);
                Value::Array(ids.into_iter().skip(keep).map(Value::from).collect())
            }
            SnapshotKind::LoadedMessage => self
                .messages
                .iter()
                .find(|message| message.id == arg)
                .map(|message| self.ai_message_brief(message))
                .unwrap_or(Value::Null),
            SnapshotKind::ChatTitle => Value::String(
                self.chats
                    .get(arg)
                    .map(|chat| chat.title.clone())
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| format!("#{arg}")),
            ),
            SnapshotKind::UserName => Value::String(
                self.users
                    .get(&arg)
                    .map(|user| user.display())
                    .unwrap_or_else(|| format!("user {arg}")),
            ),
            SnapshotKind::AllChats => {
                let list: Vec<Value> = self
                    .chats
                    .sorted()
                    .into_iter()
                    .map(|chat| {
                        let user = chat.user_id.and_then(|id| self.users.get(&id));
                        json!({
                            "chat_id": chat.id,
                            "title": chat.title,
                            "kind": match chat.kind {
                                ChatKind::Private => "private",
                                ChatKind::Group => "group",
                                ChatKind::Channel => "channel",
                                ChatKind::Bot => "bot",
                                ChatKind::Saved => "saved",
                                ChatKind::Secret => "secret",
                            },
                            "user_id": chat.user_id,
                            "is_bot": user.map(|user| user.is_bot).unwrap_or(false),
                            "is_deleted": user.map(|user| user.deleted).unwrap_or(false),
                            "is_support": user.map(|user| user.is_support).unwrap_or(false),
                            "archived": chat.archived,
                        })
                    })
                    .collect();
                Value::Array(list)
            }
            SnapshotKind::IsMock => Value::Bool(self.mock),
        }
    }

    fn ai_message_brief(&self, message: &MessageView) -> Value {
        let text = if message.content.plain_text().is_empty() {
            message.text.clone()
        } else {
            message.content.plain_text().to_string()
        };
        let sender_id = if message.sender_chat {
            format!("chat:{}", -message.sender_id)
        } else {
            format!("user:{}", message.sender_id)
        };
        let mut value = json!({
            "message_id": message.id,
            "date": message.date,
            "sender": message.sender,
            "sender_id": sender_id,
            "text": text,
        });
        if message.outgoing {
            value["outgoing"] = Value::Bool(true);
        }
        if message.reply_to_id > 0 {
            value["reply_to_message_id"] = Value::from(message.reply_to_id);
        }
        if message.album_id > 0 {
            value["album_id"] = Value::from(message.album_id);
        }
        value
    }

    /// 当前所在的线程（评论线程）；论坛话题暂由调用方传 topic_id，未接 UI 时为空。
    fn ai_thread_ref(&self, chat_id: i64) -> Option<crate::ai::engine::ThreadRef> {
        let thread = self.thread.as_ref()?;
        if thread.discussion_chat_id == 0 || thread.thread_id == 0 {
            return None;
        }
        Some(crate::ai::engine::ThreadRef {
            id: thread.thread_id,
            chat_id: thread.discussion_chat_id,
            kind: "comment".to_string(),
        })
        .filter(|_| chat_id == thread.channel_id)
    }

    /// 群 / 频道里 AI 的写权限；私聊不限制（只在群里传 perms）。
    fn ai_turn_permissions(&self, chat_id: i64) -> Option<TurnPermissions> {
        let chat = self.chats.get(chat_id)?;
        match chat.kind {
            ChatKind::Group | ChatKind::Channel => Some(TurnPermissions {
                delete_messages: false,
                restrict_members: false,
                can_post: true,
            }),
            _ => None,
        }
    }
}

impl App {
    /// 活动条占用的**底部布局**高度：只算收起态（头行 + 审批行）。
    ///
    /// 展开的详细内容向上浮在消息区上，不占底部布局，
    /// 展开/收起不会让消息列表和输入框跳位置。
    pub(crate) fn ai_strip_reserved_height(&self, chat_id: i64) -> f32 {
        if !self.ai_strip_visible(chat_id) {
            return 0.0;
        }
        let turn = self.ai.turn(chat_id);
        let approval = turn.map(|turn| turn.approval.is_some()).unwrap_or(false);
        self.ai_strip.collapsed_height(approval)
    }

    /// 活动条条目（消息区把这份只读数据交给 `ai_activity_strip::entry`）。
    pub(crate) fn ai_strip_entries(
        &self,
        chat_id: i64,
    ) -> Vec<crate::ui::components::ai_activity_strip::AiActivityEntry> {
        let mut out = Vec::new();
        if let Some(turn) = self.ai.turn(chat_id) {
            for entry in &turn.entries {
                let kind = match entry.kind.as_str() {
                    "thinking" => crate::ui::components::ai_activity_strip::AiEntryKind::Thinking,
                    "output" => crate::ui::components::ai_activity_strip::AiEntryKind::Output,
                    "tool" => crate::ui::components::ai_activity_strip::AiEntryKind::Tool,
                    _ => crate::ui::components::ai_activity_strip::AiEntryKind::User,
                };
                let mut view = crate::ui::components::ai_activity_strip::AiActivityEntry::new(
                    entry.id.clone(),
                    kind,
                    entry.text.clone(),
                );
                view.input = entry.input.clone();
                view.output = entry.output.clone();
                view.status = match entry.status.as_str() {
                    "ok" => crate::ui::components::ai_activity_strip::AiEntryStatus::Ok,
                    "error" => crate::ui::components::ai_activity_strip::AiEntryStatus::Error,
                    _ => crate::ui::components::ai_activity_strip::AiEntryStatus::Running,
                };
                view.thought_ms = entry.thought_ms;
                out.push(view);
            }
        }
        out
    }

    pub(crate) fn ai_strip_approval(
        &self,
        chat_id: i64,
    ) -> Option<crate::ui::components::ai_activity_strip::AiApprovalLine> {
        let approval = self.ai.turn(chat_id)?.approval.as_ref()?;
        Some(crate::ui::components::ai_activity_strip::AiApprovalLine {
            title: approval.title.clone(),
            reason: Some(approval.reason.clone()).filter(|reason| !reason.is_empty()),
        })
    }
}

/// 毫秒时间戳 -> 「刚刚 / N 分钟前 / N 小时前 / 日期」（会话列表副标题用）。
fn relative_time(ms: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    let now = crate::ai::store::now_ms();
    let secs = now.saturating_sub(ms) / 1000;
    if secs < 60 {
        "LessMinuteAgo".to_string()
    } else if secs < 3600 {
        format!("{} 分钟前", secs / 60)
    } else if secs < 86_400 {
        format!("{} 小时前", secs / 3600)
    } else if secs < 86_400 * 30 {
        format!("{} 天前", secs / 86_400)
    } else {
        let days = secs / 86_400;
        format!("{} 个月前", days / 30)
    }
}

impl App {
    /// 打开会话后把存下来的活动条铺回来（只在该聊天还没有轮次状态时做一次）。
    pub(crate) fn ai_hydrate_turn(&mut self, chat_id: i64) {
        if self.ai.turns.contains_key(&chat_id) {
            return;
        }
        let Some(conversation_id) = self.ai.store.active_id(chat_id) else {
            return;
        };
        self.ai_load_conversation_activity(chat_id, &conversation_id);
    }

    /// 会话管理弹窗（全局前景层，每帧一次）。
    pub(crate) fn ai_conversation_dialog_ui(&mut self, ui: &mut egui::Ui) {
        if !self.ai_dialog.open {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            self.ai_dialog.open = false;
            return;
        };
        let rows: Vec<crate::ui::overlays::ai_conversation_dialog::AiConversationRow> = self
            .ai
            .store
            .list(chat_id)
            .into_iter()
            .map(
                |conversation| crate::ui::overlays::ai_conversation_dialog::AiConversationRow {
                    id: conversation.id.clone(),
                    title: conversation.title.clone(),
                    requests: conversation.usage.requests,
                    context_used: conversation.usage.last_input_tokens,
                    context_limit: conversation.usage.context_length,
                    updated_at: conversation.updated_at,
                    active: conversation.active,
                },
            )
            .collect();
        let chat_title = self
            .chats
            .get(chat_id)
            .map(|chat| chat.title.clone())
            .unwrap_or_default();
        let now = crate::ai::store::now_ms() as f64;
        let ctx = ui.ctx().clone();
        let actions = self.ai_dialog.show(ui, &ctx, &chat_title, &rows, now);
        for action in actions {
            match action {
                crate::ui::overlays::ai_conversation_dialog::AiConversationAction::Close => {
                    self.ai_dialog.open = false;
                }
                crate::ui::overlays::ai_conversation_dialog::AiConversationAction::New => {
                    self.ai_dialog.open = false;
                    let conversation = self.ai.store.create(chat_id, "新对话");
                    self.ai_load_conversation_activity(chat_id, &conversation.id);
                    self.ai_refresh_settings_conversations();
                    ui.ctx().request_repaint();
                }
                crate::ui::overlays::ai_conversation_dialog::AiConversationAction::Open(id) => {
                    self.ai_dialog.open = false;
                    self.ai.store.set_active(chat_id, &id);
                    self.ai_load_conversation_activity(chat_id, &id);
                    self.ai_refresh_settings_conversations();
                    ui.ctx().request_repaint();
                }
                crate::ui::overlays::ai_conversation_dialog::AiConversationAction::Rename(
                    id,
                    title,
                ) => {
                    let _ = self.ai.store.rename(chat_id, &id, &title);
                    self.ai_refresh_settings_conversations();
                }
                crate::ui::overlays::ai_conversation_dialog::AiConversationAction::Delete(id) => {
                    self.ai.store.delete(chat_id, &id);
                    if let Some(next) = self
                        .ai
                        .store
                        .list(chat_id)
                        .first()
                        .map(|conversation| conversation.id.clone())
                    {
                        self.ai.store.set_active(chat_id, &next);
                        self.ai_load_conversation_activity(chat_id, &next);
                    } else {
                        if let Some(turn) = self.ai.turns.get_mut(&chat_id) {
                            turn.entries.clear();
                            turn.conversation_id.clear();
                        }
                    }
                    self.ai_refresh_settings_conversations();
                }
            }
        }
    }

    /// 切会话后把活动条铺回历史（有中断现场优先用它）。
    pub(crate) fn ai_load_conversation_activity(&mut self, chat_id: i64, conversation_id: &str) {
        let snapshot = self
            .ai
            .store
            .turn(chat_id)
            .filter(|snapshot| snapshot.conversation_id == conversation_id);
        let entries = snapshot
            .and_then(|snapshot| {
                serde_json::from_value::<Vec<crate::ai::host::AiActivityEntry>>(snapshot.entries)
                    .ok()
            })
            .filter(|entries| !entries.is_empty())
            .unwrap_or_else(|| {
                let history = self.ai.store.history(chat_id, conversation_id);
                ai_entries_from_history(&history)
            });
        let turn = self.ai.turn_mut(chat_id);
        turn.conversation_id = conversation_id.to_string();
        turn.entries = entries;
        turn.approval = None;
        turn.error = None;
        turn.busy = false;
    }

    /// 输入框下方上下文用量行的只读数据（绘制在 `ai_input::entry` 里）。
    pub(crate) fn ai_context_info_data(
        &self,
        chat_id: i64,
    ) -> Option<crate::ui::components::ai_context_info::AiContextData> {
        let conversation = self
            .ai
            .store
            .list(chat_id)
            .into_iter()
            .find(|conversation| conversation.active)?;
        Some(crate::ui::components::ai_context_info::AiContextData {
            requests: conversation.usage.requests,
            input_tokens: conversation.usage.input_tokens,
            output_tokens: conversation.usage.output_tokens,
            cached_tokens: conversation.usage.cached_tokens,
            last_input_tokens: conversation.usage.last_input_tokens,
            last_output_tokens: conversation.usage.last_output_tokens,
            context_length: conversation.usage.context_length,
        })
    }
}

/// 历史消息 -> 活动条条目（打开旧会话时铺回用）。
fn ai_entries_from_history(
    history: &[crate::ai::protocol::ChatMessage],
) -> Vec<crate::ai::host::AiActivityEntry> {
    let mut out = Vec::new();
    let mut tool_ids: std::collections::HashMap<String, usize> = Default::default();
    let mut seq = 0usize;
    for message in history {
        match message.role.as_str() {
            "user" => {
                seq += 1;
                out.push(crate::ai::host::AiActivityEntry {
                    id: format!("h-{seq}-user"),
                    kind: "user".into(),
                    text: message.text.clone(),
                    status: "ok".into(),
                    ..Default::default()
                });
            }
            "assistant" => {
                if !message.reasoning.is_empty() {
                    seq += 1;
                    out.push(crate::ai::host::AiActivityEntry {
                        id: format!("h-{seq}-think"),
                        kind: "thinking".into(),
                        text: message.reasoning.clone(),
                        status: "ok".into(),
                        thought_ms: message.thought_ms,
                        ..Default::default()
                    });
                }
                if !message.text.is_empty() {
                    seq += 1;
                    out.push(crate::ai::host::AiActivityEntry {
                        id: format!("h-{seq}-out"),
                        kind: "output".into(),
                        text: message.text.clone(),
                        status: "ok".into(),
                        ..Default::default()
                    });
                }
                for call in &message.tool_calls {
                    seq += 1;
                    tool_ids.insert(call.id.clone(), out.len());
                    out.push(crate::ai::host::AiActivityEntry {
                        id: format!("h-{seq}-tool"),
                        kind: "tool".into(),
                        text: call.name.clone(),
                        input: Some(
                            serde_json::to_string_pretty(&call.arguments).unwrap_or_default(),
                        ),
                        status: "running".into(),
                        ..Default::default()
                    });
                }
            }
            "tool" => {
                if let Some(index) = tool_ids.get(&message.tool_call_id).copied() {
                    if let Some(entry) = out.get_mut(index) {
                        entry.output = Some(message.text.clone());
                        entry.status = if message.text.contains("\"error\"") {
                            "error".into()
                        } else {
                            "ok".into()
                        };
                    }
                }
            }
            _ => {}
        }
    }
    out
}

impl App {
    /// 接管页候选私聊：从会话列表筛「私聊 / 非机器人 / 非已注销」，最多 40 条。
    pub(crate) fn ai_refresh_takeover_candidates(&mut self) {
        let mut candidates: Vec<String> = Vec::new();
        let mut candidate_chats: Vec<i64> = Vec::new();
        for chat in self.chats.sorted() {
            if !matches!(chat.kind, ChatKind::Private) {
                continue;
            }
            let Some(user_id) = chat.user_id else {
                continue;
            };
            let Some(user) = self.users.get(&user_id) else {
                continue;
            };
            if user.is_bot || user.deleted || user.is_support {
                continue;
            }
            if Some(user_id) == self.self_user_id {
                continue;
            }
            if chat.title.trim().is_empty() {
                continue;
            }
            candidates.push(chat.title.clone());
            candidate_chats.push(chat.id);
            if candidates.len() >= 40 {
                break;
            }
        }
        self.settings.ai_extra.takeover_candidates = candidates;
        self.settings.ai_extra.takeover_candidate_chats = candidate_chats;
        // 旧配置只有标题：按唯一标题尽力补一次 chat_id，之后运行时只认 id。
        for takeover in &mut self.settings.ai_extra.takeover_chats {
            if takeover.chat_id != 0 {
                continue;
            }
            let matches: Vec<i64> = self
                .chats
                .sorted()
                .into_iter()
                .filter(|chat| matches!(chat.kind, ChatKind::Private))
                .filter(|chat| chat.title == takeover.title)
                .map(|chat| chat.id)
                .collect();
            if let [chat_id] = matches.as_slice() {
                takeover.chat_id = *chat_id;
            }
        }
    }

    /// 接管页头像：按会话标题索引真实头像与强调色，供设置页绘制。
    ///
    /// 头像先取用户资料图、再退回会话图，颜色取 `user.accent_color_id`。
    pub(crate) fn ai_takeover_avatars(&self) -> crate::ui::pages::settings_ai::TakeoverAvatars {
        use crate::ui::pages::settings_ai::TakeoverAvatar;
        let mut avatars = HashMap::new();
        for chat in self.chats.sorted() {
            if !matches!(chat.kind, ChatKind::Private) {
                continue;
            }
            let user = chat.user_id.and_then(|id| self.users.get(&id));
            let photo = user
                .and_then(|user| user.photo.clone())
                .or_else(|| chat.photo.clone());
            let accent = user.map(|user| user.accent).unwrap_or(chat.accent);
            avatars.insert(chat.title.clone(), TakeoverAvatar { photo, accent });
        }
        avatars
    }
}

impl App {
    /// 右键翻译：用设置里选中的 AI 供应商翻译一条消息（net_extra.provider_message == 3）。
    pub(crate) fn ai_translate_message(&mut self, message_id: i64) {
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        if self.ai.translate_rx.is_some() {
            toast::warning("上一条 AI 翻译还在进行");
            return;
        }
        // 文本 / caption / 相册组的 caption 走统一入口（媒体 caption、相册兄弟兜底都在那里）。
        let text =
            crate::app::chat_actions::message_text_for_translation(&self.messages, message_id);
        if text.is_empty() {
            toast::info(crate::i18n::tr("NoText", "没有可翻译的文本"));
            return;
        }
        // 来源：设置 → 翻译 → 备用 AI 供应商 / 模型（net_extra.ai_provider / ai_model）。
        // 选中项不可用时回落到第一个可用供应商（见 settings::ai::translate_provider）。
        let Some((provider, model)) = crate::settings::ai::translate_provider(
            &self.settings.ai_extra.providers,
            self.settings.net_extra.ai_provider,
            self.settings.net_extra.ai_model,
        ) else {
            // AI 是用户显式选的提供方：没配 Key 必须报错，不能静默什么都不做。
            let detail = "未配置 AI 翻译供应商：请先在设置 → AI 里添加供应商和 API Key".to_string();
            crate::ui::pages::message::translation::note_failure(message_id);
            eprintln!("[translate] ai provider missing: {detail}");
            toast::error(detail);
            return;
        };
        let target = crate::translate::target_code(
            self.settings.translate.target,
            self.settings.language.index,
        )
        .to_string();
        let endpoint = provider.endpoint.trim().trim_end_matches('/').to_string();
        let api_key = provider.api_key.clone();
        let format = crate::ai::protocol::Format::of_index(provider.format);
        let model_id = model.id.clone();
        let custom_headers = provider.headers.clone();
        crate::ui::pages::message::translation::begin_request(message_id);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("ai-translate".to_string())
            .spawn(move || {
                let headers =
                    crate::ai::protocol::parse_custom_headers(&custom_headers)
                        .unwrap_or_default();
                let messages = vec![
                    crate::ai::protocol::ChatMessage {
                        role: "system".into(),
                        text: "You are a professional translation engine. Translate the user's text into the target language. Preserve line breaks, punctuation, numbers and formatting. Output ONLY the translated text - no explanations, no quotes, no prefixes.".to_string(),
                        ..Default::default()
                    },
                    crate::ai::protocol::ChatMessage {
                        role: "user".into(),
                        text: format!("Target language: {target}

{text}"),
                        ..Default::default()
                    },
                ];
                let client = crate::ai::protocol::ChatClient {
                    format,
                    endpoint: &endpoint,
                    api_key: &api_key,
                    model: &model_id,
                    tools: &[],
                    effort: None,
                    max_output_tokens: Some(4096),
                    hosted_web_search: false,
                    headers: &headers,
                };
                let result = client.generate(&messages).map(|reply| reply.text.trim().to_string());
                let _ = tx.send((
                    chat_id,
                    message_id,
                    crate::translate::Provider::Ai,
                    result,
                ));
            })
            .ok();
        self.ai.translate_rx = Some(rx);
    }

    /// 右键翻译：用设置里显式选择的 Google / 微软 Bing 网页接口翻译一条消息。
    pub(crate) fn web_translate_message(
        &mut self,
        message_id: i64,
        provider: crate::translate::Provider,
    ) {
        let Some(chat_id) = self.selected_chat else {
            toast::error("没有打开的会话，无法翻译");
            return;
        };
        if self.ai.translate_rx.is_some() {
            toast::warning("上一条翻译还在进行");
            return;
        }
        let text = super::chat_actions::message_text_for_translation(&self.messages, message_id);
        if text.trim().is_empty() {
            toast::info(crate::i18n::tr("NoText", "没有可翻译的文本"));
            return;
        }
        let target = crate::translate::target_code(
            self.settings.translate.target,
            self.settings.language.index,
        )
        .to_string();
        crate::ui::pages::message::translation::begin_request(message_id);
        let (tx, rx) = std::sync::mpsc::channel();
        let spawn = std::thread::Builder::new()
            .name("web-translate".to_string())
            .spawn(move || {
                let result = crate::translate::web::translate(provider, &text, &target);
                let _ = tx.send((chat_id, message_id, provider, result));
            });
        match spawn {
            Ok(_) => self.ai.translate_rx = Some(rx),
            Err(error) => {
                let detail = format!("无法启动翻译线程: {error}");
                self.fail_message_translation(message_id, detail);
            }
        }
    }

    /// 对 Telegram / 机翻（Google、Bing）译文做「使用 AI 校准」：
    /// 带上原文 + 现有译文请求设置里选中的 AI 供应商润色，结果原位替换译文并标记为 AI 来源。
    pub(crate) fn ai_calibrate_message(&mut self, message_id: i64) {
        let Some(chat_id) = self.selected_chat else {
            toast::error("没有打开的会话，无法翻译");
            return;
        };
        if self.ai.calibrate_rx.is_some() {
            toast::warning("上一条 AI 校准还在进行");
            return;
        }
        let Some(provider) = self.chat_actions.translation_provider(chat_id, message_id) else {
            toast::info("请先翻译这条消息");
            return;
        };
        if provider == crate::translate::Provider::Ai {
            toast::info("这条译文已经是 AI 生成");
            return;
        }
        let Some(translation) = self
            .chat_actions
            .translated
            .get(&(chat_id, message_id))
            .cloned()
        else {
            toast::info("请先翻译这条消息");
            return;
        };
        if translation.trim().is_empty() {
            toast::info("请先翻译这条消息");
            return;
        }
        let source = super::chat_actions::message_text_for_translation(&self.messages, message_id);
        if source.trim().is_empty() {
            toast::info(crate::i18n::tr("NoText", "没有可翻译的文本"));
            return;
        }
        let Some((provider_entry, model_entry)) = crate::settings::ai::translate_provider(
            &self.settings.ai_extra.providers,
            self.settings.net_extra.ai_provider,
            self.settings.net_extra.ai_model,
        ) else {
            let detail = "未配置 AI 翻译供应商：请先在设置 → AI 里添加供应商和 API Key";
            eprintln!("[translate] ai calibrate provider missing: {detail}");
            toast::error(detail);
            return;
        };
        let endpoint = provider_entry
            .endpoint
            .trim()
            .trim_end_matches('/')
            .to_string();
        let api_key = provider_entry.api_key.clone();
        let format = crate::ai::protocol::Format::of_index(provider_entry.format);
        let model = model_entry.id.clone();
        let headers = provider_entry.headers.clone();
        let target = crate::translate::target_code(
            self.settings.translate.target,
            self.settings.language.index,
        )
        .to_string();
        crate::ui::pages::message::translation::begin_request(message_id);
        toast::info(crate::i18n::tr_owned("own.common.calibrating_with_ai"));
        let (tx, rx) = std::sync::mpsc::channel();
        let spawn = std::thread::Builder::new()
            .name("ai-calibrate".to_string())
            .spawn(move || {
                let headers =
                    crate::ai::protocol::parse_custom_headers(&headers).unwrap_or_default();
                let messages = vec![
                    crate::ai::protocol::ChatMessage {
                        role: "system".into(),
                        text: "You are a professional translation editor. You will receive the source text and a machine translation. Refine the translation for accuracy, natural phrasing and fluency in the target language. Do not add, remove or explain anything. Preserve line breaks, punctuation, numbers and formatting. Output ONLY the refined translation - no explanations, no quotes, no prefixes.".to_string(),
                        ..Default::default()
                    },
                    crate::ai::protocol::ChatMessage {
                        role: "user".into(),
                        text: format!(
                            "Target language: {target}\n\nSource text:\n{source}\n\nMachine translation:\n{translation}"
                        ),
                        ..Default::default()
                    },
                ];
                let client = crate::ai::protocol::ChatClient {
                    format,
                    endpoint: &endpoint,
                    api_key: &api_key,
                    model: &model,
                    tools: &[],
                    effort: None,
                    max_output_tokens: Some(4096),
                    hosted_web_search: false,
                    headers: &headers,
                };
                let result = client
                    .generate(&messages)
                    .map(|reply| reply.text.trim().to_string());
                let _ = tx.send((chat_id, message_id, result));
            });
        match spawn {
            Ok(_) => self.ai.calibrate_rx = Some(rx),
            Err(error) => {
                self.fail_message_translation(message_id, format!("无法启动 AI 校准线程: {error}"));
            }
        }
    }

    /// AI 校准回包落库：空结果按失败处理（不覆盖旧译文）；成功则替换译文并标成 AI 来源。
    fn finish_ai_calibration(&mut self, chat_id: i64, message_id: i64, text: String) {
        if text.trim().is_empty() {
            self.fail_message_translation(message_id, "AI 校准返回了空译文".to_string());
            return;
        }
        crate::ui::pages::message::translation::note_success(message_id);
        self.chat_actions.set_translation(
            chat_id,
            message_id,
            text,
            crate::translate::Provider::Ai,
        );
        toast::success(crate::i18n::tr_owned("own.common.ai_calibration_done"));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AiJobKind {
    Style,
    Compress,
}

#[derive(Debug, Clone)]
struct AiHistoryJob {
    title: String,
    kind: AiJobKind,
    lines_with_outgoing: bool,
}

impl App {
    /// 设置页「连接测试」：实际是后台 GET 供应商的 `/models` 获取模型列表，
    /// 不是向模型发送对话请求；结果写回 provider 的可添加模型与状态。
    pub(crate) fn ai_test_provider(&mut self, provider_name: &str) {
        if self.ai.provider_probe.is_some() {
            toast::warning("上一个连接测试还没结束");
            return;
        }
        let Some(provider) = self
            .settings
            .ai_extra
            .providers
            .iter()
            .find(|provider| provider.name == provider_name)
            .cloned()
        else {
            toast::error("供应商不存在");
            return;
        };
        let endpoint = provider.endpoint.trim().to_string();
        if endpoint.is_empty() {
            toast::warning(crate::i18n::tr_owned("own.appdata.endpoint_is_empty"));
            return;
        }
        let custom_headers = match crate::ai::protocol::parse_custom_headers(&provider.headers) {
            Ok(headers) => headers,
            Err(error) => {
                toast::error(crate::i18n::tr_fmt(
                    "own.settings-misc.invalid_custom_request_headers",
                    &[error],
                ));
                return;
            }
        };
        let format = crate::ai::protocol::Format::of_index(provider.format);
        let api_key = provider.api_key;
        let name = provider.name;
        if let Some(entry) = self
            .settings
            .ai_extra
            .providers
            .iter_mut()
            .find(|entry| entry.name == name)
        {
            entry.test_state = 3;
            entry.available_models.clear();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let spawn = std::thread::Builder::new()
            .name("ai-models".to_string())
            .spawn(move || {
                let result =
                    crate::ai::protocol::fetch_models(format, &endpoint, &api_key, &custom_headers);
                let _ = tx.send(result);
            });
        match spawn {
            Ok(_) => {
                self.ai.provider_probe = Some(ProviderProbe { name, rx });
            }
            Err(error) => {
                if let Some(entry) = self
                    .settings
                    .ai_extra
                    .providers
                    .iter_mut()
                    .find(|entry| entry.name == name)
                {
                    entry.test_state = 2;
                }
                toast::error(crate::i18n::tr_fmt(
                    "own.settings-misc.failed_to_start_connection_test",
                    &[error.to_string()],
                ));
            }
        }
    }

    /// 设置页「总结」：读聊天历史 → 取本人发言 → 后台生成风格画像。
    pub(crate) fn ai_summarize_style(&mut self, title: &str) {
        self.ai_start_history_job(title, AiJobKind::Style);
    }

    /// 设置页「立即压缩」：读聊天历史 → 后台把旧摘要与新记录合并。
    pub(crate) fn ai_compress_takeover(&mut self, title: &str) {
        self.ai_start_history_job(title, AiJobKind::Compress);
    }

    fn ai_start_history_job(&mut self, title: &str, kind: AiJobKind) {
        if self.ai.history_job.is_some() || self.ai.job_rx.is_some() {
            toast::warning("上一个 AI 任务还没结束");
            return;
        }
        let Some(chat_id) = self.ai_takeover_chat_id(title) else {
            toast::warning("这个私聊不在当前会话列表里");
            return;
        };
        let (limit, only_outgoing) = match kind {
            AiJobKind::Style => {
                let index = self
                    .settings
                    .ai_extra
                    .takeover_chats
                    .iter()
                    .find(|chat| chat.title == title)
                    .map(|chat| chat.style_limit)
                    .unwrap_or(1);
                (
                    crate::settings::ai::STYLE_LIMITS
                        .get(index)
                        .copied()
                        .unwrap_or(50) as i32,
                    true,
                )
            }
            AiJobKind::Compress => (60, false),
        };
        self.ai.history_seq = self.ai.history_seq.wrapping_add(1);
        let extra = format!("aihist:{}", self.ai.history_seq);
        let request = serde_json::json!({
            "@type": "getChatHistory",
            "chat_id": chat_id,
            "from_message_id": 0,
            "offset": 0,
            "limit": limit,
            "only_local": false
        });
        let request = crate::tdlib::api::TdRequest::from_value(request).with_extra(extra.clone());
        if let Err(error) = self.send_result(request) {
            self.ai_takeover_status(title, &format!("上次失败：{error}"));
            return;
        }
        self.ai.history_job = Some(AiHistoryJob {
            title: title.to_string(),
            kind,
            lines_with_outgoing: only_outgoing,
        });
        self.ai_takeover_status(
            title,
            if kind == AiJobKind::Style {
                "正在读取最近对话…"
            } else {
                "正在读取最近对话…"
            },
        );
    }

    fn ai_takeover_chat_id(&self, title: &str) -> Option<i64> {
        self.chats
            .sorted()
            .iter()
            .find(|chat| chat.title == title && matches!(chat.kind, ChatKind::Private))
            .map(|chat| chat.id)
    }

    /// getChatHistory 回包：解析消息，再起模型任务。
    pub(crate) fn ai_on_history_response(&mut self, extra: &str, update: &serde_json::Value) {
        let Some(job) = self.ai.history_job.take() else {
            return;
        };
        let _ = extra;
        let kind = update
            .get("@type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if kind == "error" {
            let message = update
                .get("message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("读取历史失败");
            self.ai_takeover_status(&job.title, &format!("上次失败：{message}"));
            return;
        }
        let messages: &[serde_json::Value] = update
            .get("messages")
            .and_then(serde_json::Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut lines: Vec<String> = Vec::new();
        for message in messages {
            let outgoing = message
                .get("is_outgoing")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let text = message
                .pointer("/content/text/text")
                .or_else(|| message.pointer("/content/caption/text"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .trim();
            if text.is_empty() {
                continue;
            }
            if job.lines_with_outgoing && !outgoing {
                continue;
            }
            lines.push(if outgoing {
                format!("本人: {text}")
            } else {
                format!("对方: {text}")
            });
        }
        if job.kind == AiJobKind::Style && lines.is_empty() {
            self.ai_takeover_status(&job.title, "上次失败：这段对话里本人还没说过话");
            return;
        }
        let messages = match job.kind {
            AiJobKind::Style => crate::ai::takeover::style_messages(
                &lines
                    .iter()
                    .map(|line| line.trim_start_matches("本人: ").to_string())
                    .collect::<Vec<_>>(),
            ),
            AiJobKind::Compress => {
                let old = self
                    .settings
                    .ai_extra
                    .takeover_chats
                    .iter()
                    .find(|chat| chat.title == job.title)
                    .map(|chat| chat.summary.clone())
                    .unwrap_or_default();
                // 压缩提示词在接管页可编辑；留空回落到内置默认。
                let prompt = crate::ai::takeover::compress_system_prompt(
                    &self.settings.ai_extra.takeover_compress_prompt,
                );
                crate::ai::takeover::compress_messages(&old, &lines, prompt)
            }
        };
        let Some((endpoint, format, api_key, model, headers)) = self.ai_takeover_target() else {
            self.ai_takeover_status(
                &job.title,
                "own.appdata.last_failure_ai_provider_model_not_configured_settings_ai",
            );
            return;
        };
        let title = job.title.clone();
        let kind = job.kind;
        let line_count = lines.len();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("ai-takeover-job".to_string())
            .spawn(move || {
                let headers =
                    crate::ai::protocol::parse_custom_headers(&headers).unwrap_or_default();
                let client = crate::ai::protocol::ChatClient {
                    format,
                    endpoint: &endpoint,
                    api_key: &api_key,
                    model: &model,
                    tools: &[],
                    effort: None,
                    max_output_tokens: Some(2400),
                    hosted_web_search: false,
                    headers: &headers,
                };
                let result = client.generate(&messages).map(|reply| reply.text);
                let _ = tx.send((kind, title, result));
            })
            .ok();
        self.ai.job_rx = Some(rx);
        let _ = line_count;
        self.ai_takeover_status(&job.title, "正在生成…");
    }

    fn ai_apply_job_result(
        &mut self,
        kind: AiJobKind,
        title: &str,
        result: Result<String, String>,
    ) {
        match result {
            Err(error) => self.ai_takeover_status(title, &format!("上次失败：{error}")),
            Ok(raw) => {
                if let Some(chat) = self
                    .settings
                    .ai_extra
                    .takeover_chats
                    .iter_mut()
                    .find(|chat| chat.title == title)
                {
                    match kind {
                        AiJobKind::Style => {
                            let style = crate::ai::takeover::tidy_style(&raw);
                            chat.style = style;
                            chat.status =
                                "已按最近对话总结（贴纸 0 种、自定义表情 0 种）".to_string();
                        }
                        AiJobKind::Compress => {
                            let summary = crate::ai::takeover::tidy_summary(&raw);
                            chat.summary = summary;
                            chat.status = "已把较早记录压进摘要".to_string();
                        }
                    }
                }
                toast::success(match kind {
                    AiJobKind::Style => "风格画像已更新",
                    AiJobKind::Compress => "上下文摘要已更新",
                });
            }
        }
    }
}

impl App {
    /// 把当前设置里的全部 MCP 值整体写入账号级 secrets.json（保存 / 删除服务器后调用）。
    pub(crate) fn ai_sync_mcp_secrets(&mut self) {
        self.ai_ensure_store();
        let mut map = HashMap::new();
        for server in &self.settings.ai_extra.mcp_servers {
            let mut env = HashMap::new();
            for row in &server.env {
                let key = row.key.trim();
                if !key.is_empty() {
                    env.insert(key.to_string(), row.value.clone());
                }
            }
            let mut headers = HashMap::new();
            for row in &server.headers {
                let key = row.key.trim();
                if !key.is_empty() {
                    headers.insert(key.to_string(), row.value.clone());
                }
            }
            let token = if server.auth == "token" {
                server.token.trim().to_string()
            } else {
                String::new()
            };
            map.insert(
                server.name.clone(),
                McpSecrets {
                    token,
                    env,
                    headers,
                },
            );
        }
        self.ai.secrets.replace_mcp(map);
        self.ai.secrets.save();
    }

    /// 设置页「测试连接」：后台连接 MCP 服务器并列出工具，结果写回表单 / 列表。
    pub(crate) fn ai_test_mcp(&mut self, name: &str) {
        if self.ai.mcp_probe.is_some() {
            toast::warning("上一个 MCP 连接测试还没结束");
            return;
        }
        let Some(server) = self
            .settings
            .ai_extra
            .mcp_servers
            .iter()
            .find(|server| server.name == name)
            .cloned()
        else {
            toast::error("MCP 服务器不存在");
            return;
        };
        let config = match mcp::config_from_server(&server) {
            Ok(config) => config,
            Err(error) => {
                self.ai_finish_mcp_probe(name, Err(error));
                return;
            }
        };
        for item in &mut self.settings.ai_extra.mcp_servers {
            if item.name == name {
                item.probe_state = 1;
                item.probe_text = crate::i18n::tr_owned("own.common.testing");
            }
        }
        if let Some(draft) = &mut self.settings.ai_extra.mcp_draft {
            if draft.name == name {
                draft.probe_state = 1;
                draft.probe_text = crate::i18n::tr_owned("own.common.testing");
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("ai-mcp-probe".to_string())
            .spawn(move || {
                let result = mcp::probe_server(&config);
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.ai.mcp_probe = Some(McpProbe {
                    name: name.to_string(),
                    rx,
                });
            }
            Err(error) => {
                self.ai_finish_mcp_probe(name, Err(format!("测试线程启动失败：{error}")));
            }
        }
    }

    fn ai_finish_mcp_probe(&mut self, name: &str, result: Result<Vec<mcp::McpTool>, String>) {
        let (state, text) = match result {
            Ok(tools) => (
                2u8,
                crate::i18n::tr_fmt(
                    "own.settings-misc.connected_tools",
                    &[tools.len().to_string()],
                ),
            ),
            Err(error) => {
                eprintln!("[mcp] 测试连接 {name} 失败：{error}");
                (
                    3u8,
                    crate::i18n::tr_fmt("own.settings-misc.connection_failed", &[error]),
                )
            }
        };
        for server in &mut self.settings.ai_extra.mcp_servers {
            if server.name == name {
                server.probe_state = state;
                server.probe_text = text.clone();
            }
        }
        if let Some(draft) = &mut self.settings.ai_extra.mcp_draft {
            if draft.name == name {
                draft.probe_state = state;
                draft.probe_text = text;
            }
        }
    }

    /// 用平台文件选择器选择技能 Markdown。桌面同步返回文件；Android 由系统 SAF 异步回传。
    pub(crate) fn ai_pick_skill_files(&mut self) {
        #[cfg(target_os = "android")]
        {
            let _ = &self;
            match crate::app_lifecycle::pick_android_skill_files() {
                Ok(()) => {}
                Err(error) => {
                    let message = match error.as_str() {
                        "busy" => crate::i18n::tr_owned("own.settings-misc.choosing_files"),
                        "no_activity" => crate::i18n::tr_owned(
                            "own.settings-misc.no_window_is_available_right_now",
                        ),
                        _ => crate::i18n::tr_fmt(
                            "own.settings-misc.ouldn_t_open_the_file_picker",
                            &[error],
                        ),
                    };
                    toast::warning(message);
                }
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            if let crate::filedlg::PickFiles::Picked(paths) =
                crate::filedlg::FileDialog::new(crate::filedlg::PickPurpose::SkillFiles)
                    .set_title(crate::i18n::tr_owned(
                        "own.settings-misc.choose_skill_files",
                    ))
                    .add_filter("Markdown", &["md"])
                    .pick_files()
            {
                self.ai_import_skill_files(&paths);
            }
        }
    }

    /// 桌面：把文件选择器返回的路径导入技能目录并刷新列表。
    #[cfg(not(target_os = "android"))]
    pub(crate) fn ai_import_skill_files(&mut self, paths: &[std::path::PathBuf]) {
        let dest = self.data_dir.join("skills");
        match crate::ai::skills::import_files(paths, &dest) {
            Ok(outcome) => {
                self.ai_refresh_settings_skills(true);
                report_skill_import(outcome.imported, outcome.skipped);
            }
            Err(error) => toast::error(error),
        }
    }

    /// Android：取 SAF 回传的暂存文件路径，导入技能目录后清理暂存文件。
    #[cfg(target_os = "android")]
    fn ai_poll_skill_import(&mut self) {
        let Some(result) = crate::app_lifecycle::take_android_skill_pick_result() else {
            return;
        };
        if !result.error.is_empty() {
            let message = match result.error.as_str() {
                "launch_failed" | "no_activity" | "read_failed" => {
                    crate::i18n::tr_owned("own.settings-misc.couldn_t_open_the_file_picker")
                }
                "mkdir_failed" => {
                    crate::i18n::tr_owned("own.settings-misc.couldn_t_create_the_skills_folder")
                }
                other => crate::i18n::tr_fmt(
                    "own.settings-misc.file_selection_failed",
                    &[other.to_string()],
                ),
            };
            toast::error(message);
            return;
        }
        if result.paths.is_empty() {
            if result.skipped > 0 {
                report_skill_import(0, result.skipped);
            }
            return;
        }
        let paths: Vec<std::path::PathBuf> =
            result.paths.iter().map(std::path::PathBuf::from).collect();
        let dest = self.data_dir.join("skills");
        let mut report = (0usize, result.skipped);
        match crate::ai::skills::import_files(&paths, &dest) {
            Ok(outcome) => {
                report.0 = outcome.imported;
                report.1 += outcome.skipped;
            }
            Err(error) => {
                toast::error(error);
                report.1 += paths.len();
            }
        }
        for path in &result.paths {
            let _ = std::fs::remove_file(path);
        }
        self.ai_refresh_settings_skills(true);
        report_skill_import(report.0, report.1);
    }

    /// 打开技能 Markdown 目录（不存在先创建）；任何失败都 toast 报告（V3）。
    pub(crate) fn ai_open_skills_dir(&mut self) {
        let dir = self.data_dir.join("skills");
        if let Err(error) = std::fs::create_dir_all(&dir) {
            toast::error(format!("创建技能目录失败：{error}"));
            return;
        }
        #[cfg(target_os = "android")]
        {
            let _ = &dir;
            toast::warning("当前平台不支持打开目录，请手动访问技能目录");
            return;
        }
        #[cfg(not(target_os = "android"))]
        {
            #[cfg(target_os = "windows")]
            let spawned = std::process::Command::new("explorer.exe").arg(&dir).spawn();
            #[cfg(target_os = "macos")]
            let spawned = std::process::Command::new("open").arg(&dir).spawn();
            #[cfg(all(unix, not(target_os = "macos")))]
            let spawned = std::process::Command::new("xdg-open").arg(&dir).spawn();
            match spawned {
                Ok(_) => {}
                Err(error) => toast::error(format!("打开技能目录失败：{error}")),
            }
        }
    }

    /// 保存搜索 API Key（设置页「AI 工具」）：内存 + 应用级 secrets.json 同时写。
    pub(crate) fn ai_save_search_key(&mut self, key: &str) {
        let key = key.trim().to_string();
        self.settings.ai_extra.search_key_draft = key.clone();
        self.settings.ai_extra.search_key_saved = !key.is_empty();
        self.ai.app_secrets.set_search_key(&key);
        self.ai.app_secrets.save();
        if key.is_empty() {
            toast::warning("搜索 Key 已清空");
        } else {
            toast::success("搜索 Key 已保存");
        }
    }
}
