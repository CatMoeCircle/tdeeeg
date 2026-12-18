//! AI 助手设置扩展状态（供应商 / 模型 / 工具 / 接管 / 对话）。
//!
//! 本文件由对应设置页子模块独占维护：页面需要的新选项状态都加在这里，
//! 不要改 `src/settings/mod.rs`（那边只挂一个字段）。
//!
//! 生产构建只保存真实用户输入与本地偏好，不灌入演示供应商、会话或接管数据；
//! 仅 demo feature 注入演示列表。AI runtime、钥匙串与自动回复尚未接入。

/// 供应商下单模型的推理档位（AiThinkingLevel：档位名 → 发给接口的 API 参数值）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiThinkingLevel {
    pub level: String,
    pub value: String,
}

/// 供应商下的一个模型条目（id + 展示名 + 展开的元数据）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiModelEntry {
    pub id: String,
    /// 展示名（空 = 显示 id）
    pub name: String,
    /// 「更多选项」是否展开（仅界面状态，不持久化）
    #[serde(skip)]
    pub open: bool,
    /// 上下文长度（0 = 未设置）
    pub context_length: u32,
    /// 最大输出 token（0 = 未设置）
    pub max_output: u32,
    /// 输入模态位图：1 text / 2 image / 4 audio / 8 video / 16 file（0 = 未设置）
    pub modality: u8,
    /// 是否启用推理等级（关 = 不发送思考参数）
    pub think_on: bool,
    /// 推理档位表（档位名 → API 参数值）
    pub thinking: Vec<AiThinkingLevel>,
}

impl AiModelEntry {
    /// 新建一个只填了 ID 的模型条目（展示名留空 = 显示 ID）。
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            ..Default::default()
        }
    }

    /// 从「连接测试」获取到的供应商模型条目创建本地模型配置：
    /// 自动带入展示名与供应商声明的上下文 / 输出上限（0 保持未设置）。
    pub fn from_remote(model: &crate::ai::protocol::RemoteModel) -> Self {
        let id = model.id.trim();
        let mut entry = Self::new(id);
        let name = model.name.trim();
        if !name.is_empty() && name != id {
            entry.name = name.to_owned();
        }
        entry.context_length = model.context_length;
        entry.max_output = model.max_output;
        entry
    }
}

/// 供应商条目（供应商胶囊 + 就地编辑）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiProviderEntry {
    pub name: String,
    pub endpoint: String,
    /// API Key：敏感项，不写配置文件 / 不随导出泄露
    #[serde(skip)]
    pub api_key: String,
    /// 该供应商已添加的模型（第一个即胶囊/行上显示的模型）
    pub models: Vec<AiModelEntry>,
    /// 接口协议：0 = OpenAI Completions，1 = OpenAI Responses，2 = Anthropic
    pub format: usize,
    /// 图标 key：对应`ui::components::ai_icons` 里的 品牌图标；空串 = 默认首字母头像
    pub icon: String,
    /// 自定义请求头（原始文本，每行一条 `Key: Value`）。
    ///
    /// 留空 = 只用默认头（含 APP 来源字段 `User-Agent`）；同名头覆盖默认值，
    /// 其它默认头不受影响。解析/校验见 `ai::protocol::parse_custom_headers`。
    pub headers: String,
    pub is_default: bool,
    /// 连接测试状态：0 未测 / 1 成功 / 2 失败 / 3 获取模型列表中（仅界面状态，不持久化）
    #[serde(skip)]
    pub test_state: usize,
    /// 连接测试从供应商拉取到的可添加模型（仅本次会话，不持久化）
    #[serde(skip)]
    pub available_models: Vec<crate::ai::protocol::RemoteModel>,
    /// 新增但还没保存的草稿（仅界面状态，不持久化）
    #[serde(skip)]
    pub pending: bool,
}

impl AiProviderEntry {
    #[cfg(feature = "demo")]
    fn make(
        name: &str,
        endpoint: &str,
        api_key: &str,
        models: &[&str],
        icon: &str,
        is_default: bool,
    ) -> Self {
        Self {
            name: name.to_owned(),
            endpoint: endpoint.to_owned(),
            api_key: api_key.to_owned(),
            models: models.iter().map(|m| AiModelEntry::new(m)).collect(),
            format: 0,
            icon: icon.to_owned(),
            headers: String::new(),
            is_default,
            test_state: 0,
            available_models: Vec::new(),
            pending: false,
        }
    }

    /// 未保存的新供应商（点「添加供应商」时创建）。
    pub fn new_pending() -> Self {
        Self {
            name: String::new(),
            endpoint: String::new(),
            api_key: String::new(),
            models: Vec::new(),
            format: 0,
            icon: String::new(),
            headers: String::new(),
            is_default: false,
            test_state: 0,
            available_models: Vec::new(),
            pending: true,
        }
    }

    /// 是否已配置 API Key。
    pub fn has_key(&self) -> bool {
        !self.api_key.trim().is_empty()
    }
}

/// AI 历史对话条目（按 chat_id 分组）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiConversationEntry {
    /// 所属聊天 id（运行时切换 / 打开聊天用）
    #[serde(default)]
    pub chat_id: i64,
    /// 运行时会话 id（切换 / 重命名 / 删除用）
    #[serde(default)]
    pub id: String,
    /// 所属聊天标题
    pub chat: String,
    pub title: String,
    /// 最近更新时间（由 AI runtime 提供）
    pub updated: String,
    pub requests: u32,
    /// 该聊天当前的会话
    pub current: bool,
}

/// AI 工具条目（名字 / 说明 aiTools/）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiToolEntry {
    pub name: String,
    pub desc: String,
    /// 0 = 只读，1 = 写入，2 = 本地
    pub kind: usize,
    pub enabled: bool,
    /// 写类工具需要审核
    pub needs_approval: bool,
    /// 跳过审核（要先过一次风险提示）
    pub skip_approval: bool,
}

/// 自定义 MCP 服务器的一条环境变量 / 请求头。
///
/// 值不写进 settings.json（`#[serde(skip)]`）：启动后由 `ai/secrets.json` 回填到内存，
/// 导出配置也不会带走密钥。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiMcpRow {
    pub key: String,
    /// 界面是否按密钥（密码框）显示
    pub secret: bool,
    #[serde(skip)]
    pub value: String,
}

/// 自定义 MCP 服务器配置（UI 行；运行时由 `ai::mcp::config_from_server` 转成客户端配置）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiMcpServer {
    pub name: String,
    /// "stdio" = 本地命令；“http” = Streamable HTTP
    pub transport: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<AiMcpRow>,
    pub cwd: String,
    pub url: String,
    pub headers: Vec<AiMcpRow>,
    /// “none” | “token”
    pub auth: String,
    pub enabled: bool,
    /// 工具调用不逐次弹审核卡片
    pub auto_approve: bool,
    #[serde(skip)]
    pub token: String,
    /// 连接测试状态：0 未测 / 1 测试中 / 2 成功 / 3 失败（仅界面状态）
    #[serde(skip)]
    pub probe_state: u8,
    #[serde(skip)]
    pub probe_text: String,
}

impl AiMcpServer {
    /// 新建服务器表单的默认值：与 DSH 连接器一致，默认远程 URL、无认证。
    pub fn new_draft() -> Self {
        Self {
            transport: "http".to_string(),
            auth: "none".to_string(),
            enabled: true,
            ..Default::default()
        }
    }

    pub fn is_stdio(&self) -> bool {
        self.transport == "stdio"
    }

    /// 列表行上的目标摘要：本地命令或 URL。
    pub fn target(&self) -> &str {
        if self.is_stdio() {
            self.command.trim()
        } else {
            self.url.trim()
        }
    }
}

/// 保存 / 启用本地命令前的风险确认动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpRiskAction {
    /// 保存表单（新建本地命令，或保存一个当前启用的本地命令）
    Save,
    /// 从列表把某个本地命令服务器切到启用
    Enable(String),
}

/// 已配置接管的私聊（逐个私聊授权，卡片默认折叠）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiTakeoverChat {
    pub title: String,
    pub enabled: bool,
    /// 卡片是否展开（仅界面状态，不持久化）
    #[serde(skip)]
    pub expanded: bool,
    /// 接管方式：0 = 模仿我，1 = AI 接管
    pub mode: usize,
    /// 风格画像（模仿我模式点「总结」后才有）
    pub style: String,
    /// 风格画像取材条数下标（STYLE_LIMITS）
    pub style_limit: usize,
    /// 回复延迟（秒）
    pub delay_sec: u32,
    /// 补充设定
    pub instructions: String,
    /// 上下文摘要
    pub summary: String,
    /// 会话条数（由 AI runtime 提供）
    pub session_len: usize,
    /// 状态行文案（由 AI runtime 提供）
    pub status: String,
}

/// 风格画像「取材条数」档位。
pub const STYLE_LIMITS: [usize; 4] = [30, 50, 100, 200];
/// 「闲置多久算闲置」档位。
pub const IDLE_MINUTES: [usize; 5] = [1, 5, 15, 30, 60];

/// AI 助手设置扩展状态（供应商 / 模型 / 工具 / 接管 / 对话）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiExtra {
    /// 本地非零默认值是否已初始化；demo 列表也只在 demo 构建首次灌入
    pub initialized: bool,

    // ── 聊天输入框──
    /// 输入框类型：false = 普通消息输入框，true = AI 输入框
    pub input_ai: bool,
    /// 输入框里显示「普通 / AI」互切按钮（默认关闭）
    pub switch_button: bool,

    // ── 工具──
    /// 对话结束后把工具调用收成一行
    pub collapse_tool_calls: bool,
    /// 工具清单
    pub tools: Vec<AiToolEntry>,
    /// 停用的技能名（技能文件来自 `<数据目录>/skills`）
    pub skills_disabled: Vec<String>,
    /// 扫描到的技能（仅界面状态；由 App 在页面渲染前刷新）
    #[serde(skip)]
    pub skills: Vec<crate::ai::skills::SkillInfo>,
    /// 技能目录（仅界面状态）
    #[serde(skip)]
    pub skills_dir: String,
    /// 上次扫描技能的时间（仅界面状态，节流用）
    #[serde(skip)]
    pub skills_checked_at: Option<std::time::Instant>,
    /// 自定义 MCP 服务器
    pub mcp_servers: Vec<AiMcpServer>,
    /// 新增 / 编辑 MCP 服务器的表单草稿（仅界面状态）
    #[serde(skip)]
    pub mcp_draft: Option<AiMcpServer>,
    /// 当前表单是否在编辑已有服务器（名字不可改）
    #[serde(skip)]
    pub mcp_editing: bool,
    /// 表单是否提交过（显示校验错误）
    #[serde(skip)]
    pub mcp_submitted: bool,
    /// 表单是否有未保存修改（决定连接测试是否可用）
    #[serde(skip)]
    pub mcp_dirty: bool,
    /// 待确认的本地命令风险动作
    #[serde(skip)]
    pub mcp_risk: Option<McpRiskAction>,
    /// 风险确认弹窗里的勾选状态
    #[serde(skip)]
    pub mcp_risk_ack: bool,
    /// 待确认删除的服务器名
    #[serde(skip)]
    pub mcp_delete: Option<String>,
    /// 待确认跳过审核的工具下标（仅界面状态，不持久化）
    #[serde(skip)]
    pub skip_confirm: Option<usize>,

    // ── 生成参数：温度 / 最大 tokens / 上下文长度 ──
    pub max_tokens: u32,
    pub context_length: u32,

    // ── 联网搜索（AI 工具页，这里在主页也给一份入口）──
    pub search_enabled: bool,
    pub search_endpoint: String,
    pub search_model: String,
    /// 搜索 Key 是否已保存（敏感项不写配置；重启后需重新填写）
    #[serde(skip)]
    pub search_key_saved: bool,
    /// 正在输入的搜索 Key（仅界面状态，不持久化）
    #[serde(skip)]
    pub search_key_draft: String,

    // ── 供应商与模型（供应商胶囊 + 就地编辑）──
    pub providers: Vec<AiProviderEntry>,
    pub selected_provider: usize,
    /// 正在输入的「新增模型」ID（仅界面状态，不持久化）
    #[serde(skip)]
    pub model_query: String,
    /// 「自定义」（图标 / 协议）小节是否展开（仅界面状态，不持久化）
    #[serde(skip)]
    pub provider_custom_open: bool,
    /// 「模型列表」卡片是否展开（仅界面状态，不持久化）
    #[serde(skip)]
    pub provider_models_open: bool,

    // ── 对话管理 ──
    pub conversations: Vec<AiConversationEntry>,
    #[serde(skip)]
    pub conv_query: String,
    /// 正在重命名的对话下标（仅界面状态，不持久化）
    #[serde(skip)]
    pub conv_edit: Option<usize>,
    #[serde(skip)]
    pub conv_edit_title: String,
    /// 正在等待删除确认的对话下标（仅界面状态，不持久化）
    #[serde(skip)]
    pub conv_delete: Option<usize>,

    // ── 私聊接管：范围 / 时段 / 名单 / 记录 ──
    pub takeover_enabled: bool,
    /// 接管时机：0 = 始终，1 = 仅 App 在后台，2 = 闲置一段时间
    pub takeover_activation: usize,
    pub takeover_idle_minutes: usize,
    /// 接管时段
    pub takeover_hour_from: u8,
    pub takeover_hour_to: u8,
    /// 上下文压缩的提示词（模型可见；用户可自己编辑，留空 = 内置默认）
    pub takeover_compress_prompt: String,
    /// 已接管私聊
    pub takeover_chats: Vec<AiTakeoverChat>,
    /// 可添加的私聊候选（生产默认空，demo 才灌入演示数据）
    pub takeover_candidates: Vec<String>,
    #[serde(skip)]
    pub takeover_query: String,
}

impl AiExtra {
    /// 首次进入页面时初始化本地偏好；演示列表只在 demo feature 下灌入。
    pub fn ensure_defaults(&mut self) {
        if !self.initialized {
            self.initialized = true;
            // 对话结束收起工具调用、工具审核每次询问
            self.collapse_tool_calls = true;
            self.takeover_activation = 0;
            self.takeover_idle_minutes = 15;
            self.takeover_hour_from = 22;
            self.takeover_hour_to = 8;
            // 仅 demo 构建灌入演示列表；生产构建保留真实用户输入，默认 Vec 为空。
            #[cfg(feature = "demo")]
            {
                self.providers = default_providers();
                for provider in &mut self.providers {
                    provider.available_models = demo_available_models(&provider.name);
                }
                self.conversations = default_conversations();
                self.tools = default_tools();
            }
        }
        // 工具清单是运行时注册表的镜像（生产构建同样填充；用户关掉的工具在运行时被过滤）。
        // 注册表新增工具（如后面加入的 load_skill）时，旧配置也要补上条目，否则设置页看不到它。
        for meta in crate::ai::tools::all_tools() {
            if self.tools.iter().any(|item| item.name == meta.name) {
                continue;
            }
            self.tools.push(AiToolEntry {
                name: meta.name.to_string(),
                desc: meta.desc.to_string(),
                kind: match meta.kind {
                    crate::ai::tools::ToolKind::Read => 0,
                    crate::ai::tools::ToolKind::Write => 1,
                    crate::ai::tools::ToolKind::Local => 2,
                },
                enabled: true,
                needs_approval: meta.needs_approval,
                skip_approval: false,
            });
        }
        // 压缩提示词：老配置 / 首次进入时填内置默认，之后用户在接管页里自己改。
        if self.takeover_compress_prompt.trim().is_empty() {
            self.takeover_compress_prompt =
                crate::ai::takeover::DEFAULT_COMPRESS_PROMPT.to_string();
        }
        if self.max_tokens == 0 {
            self.max_tokens = 8192;
        }
        if self.context_length == 0 {
            self.context_length = 128_000;
        }
        // 每次进页面都修正的：数值默认值 + 选中下标越界
        if self.selected_provider >= self.providers.len() {
            self.selected_provider = 0;
        }
    }
}

/// 翻译门控要用的「备用 AI 供应商 + 模型」解析。
///
/// 下标来自设置 → 翻译页（`NetExtra::ai_provider` / `ai_model`：前者是
/// `providers` 的下标，后者是该供应商 `models` 的下标）。选中项不可用
/// （越界 / 没 API Key / 没模型）时回落到第一个可用供应商；
/// 两者都没有就返回 None，由调用方报错（V3：不许静默）。
pub fn translate_provider(
    providers: &[AiProviderEntry],
    provider_index: usize,
    model_index: usize,
) -> Option<(&AiProviderEntry, &AiModelEntry)> {
    let provider = providers
        .get(provider_index)
        .filter(|provider| provider.has_key() && !provider.models.is_empty())
        .or_else(|| {
            providers
                .iter()
                .find(|provider| provider.has_key() && !provider.models.is_empty())
        })?;
    let model = provider
        .models
        .get(model_index)
        .or_else(|| provider.models.first())?;
    Some((provider, model))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(name: &str, key: &str, models: &[&str]) -> AiProviderEntry {
        AiProviderEntry {
            name: name.to_string(),
            endpoint: "https://example.com".to_string(),
            api_key: key.to_string(),
            models: models.iter().map(|id| AiModelEntry::new(id)).collect(),
            ..Default::default()
        }
    }

    /// 选中第几家供应商 / 第几个模型就取哪一家（设置 → 翻译 → 备用 AI 供应商）。
    #[test]
    fn translate_provider_honours_selected_index() {
        let providers = vec![
            provider("a", "k1", &["m1", "m2"]),
            provider("b", "k2", &["m3"]),
        ];
        let (picked, model) = translate_provider(&providers, 1, 0).expect("应选中第二家");
        assert_eq!(picked.name, "b");
        assert_eq!(model.id, "m3");

        let (picked, model) = translate_provider(&providers, 0, 1).expect("第一家第二个模型");
        assert_eq!(picked.name, "a");
        assert_eq!(model.id, "m2");

        // 模型下标越界：回落到该供应商的第一个模型。
        let (_, model) = translate_provider(&providers, 0, 9).expect("回落首个模型");
        assert_eq!(model.id, "m1");
    }

    /// 选中的供应商没 Key（或列表为空）时回落到第一个可用供应商；全不可用返回 None。
    #[test]
    fn translate_provider_falls_back_when_selection_unusable() {
        let providers = vec![
            provider("no-key", "", &["m1"]),
            provider("ok", "k", &["m2"]),
        ];
        let (picked, model) = translate_provider(&providers, 0, 0).expect("应回落到可用供应商");
        assert_eq!(picked.name, "ok");
        assert_eq!(model.id, "m2");

        assert!(translate_provider(&[], 0, 0).is_none());
        let no_models = vec![provider("empty", "k", &[])];
        assert!(translate_provider(&no_models, 0, 0).is_none());
    }

    #[test]
    fn ensure_defaults_adds_new_registry_tools_without_duplicates() {
        let mut extra = AiExtra::default();
        extra.tools.push(AiToolEntry {
            name: "get_me".to_string(),
            desc: "old".to_string(),
            kind: 0,
            enabled: false,
            needs_approval: false,
            skip_approval: false,
        });
        extra.ensure_defaults();
        assert!(extra.tools.iter().any(|tool| tool.name == "load_skill"));
        assert_eq!(
            extra
                .tools
                .iter()
                .filter(|tool| tool.name == "get_me")
                .count(),
            1
        );
        let get_me = extra
            .tools
            .iter()
            .find(|tool| tool.name == "get_me")
            .expect("get_me");
        assert!(!get_me.enabled, "已有工具的开关不能被注册表补全覆盖");
    }
}

#[cfg(feature = "demo")]
fn default_providers() -> Vec<AiProviderEntry> {
    vec![
        AiProviderEntry::make(
            "DeepSeek",
            "https://api.deepseek.com/v1",
            "sk-••••••••••••4f2a",
            &["deepseek-chat", "deepseek-reasoner"],
            "deepseek",
            true,
        ),
        AiProviderEntry::make(
            "OpenAI",
            "https://api.openai.com/v1",
            "",
            &["gpt-4o-mini", "gpt-4o"],
            "openai",
            false,
        ),
        AiProviderEntry::make(
            "小米 MiMo",
            "https://api.mimo.ai/v1",
            "",
            &["mimo-7b-rl"],
            "mimo",
            false,
        ),
        AiProviderEntry::make(
            "智谱 GLM",
            "https://open.bigmodel.cn/api/paas/v4",
            "",
            &["glm-4-air"],
            "glm",
            false,
        ),
        AiProviderEntry::make(
            "Kimi",
            "https://api.moonshot.cn/v1",
            "",
            &["moonshot-v1-8k"],
            "kimi",
            false,
        ),
        AiProviderEntry::make(
            "本地模型",
            "http://127.0.0.1:11434/v1",
            "",
            &["qwen2.5:7b"],
            "",
            false,
        ),
    ]
}

/// demo 样式截图用的模型候选：仅 `demo` 构建注入；真实构建只来自 `/models` 请求。
#[cfg(feature = "demo")]
fn demo_available_models(provider_name: &str) -> Vec<crate::ai::protocol::RemoteModel> {
    use crate::ai::protocol::RemoteModel;
    match provider_name {
        "DeepSeek" => vec![
            RemoteModel {
                id: "deepseek-flash".to_string(),
                name: "DeepSeek-V4.1-Flash".to_string(),
                context_length: 1_000_000,
                max_output: 393_000,
            },
            RemoteModel {
                id: "deepseek-v4-pro".to_string(),
                name: "DeepSeek-V4-Pro".to_string(),
                context_length: 1_000_000,
                max_output: 393_000,
            },
        ],
        "小米 MiMo" => [
            "mimo-v2.5-asr",
            "mimo-v2.5-tts",
            "mimo-v2.5-tts-voiceclone",
            "mimo-v2.5-tts-voicedesign",
            "mimo-v2.6-flash",
            "mimo-v2.6-pro",
            "mimo-v2.6-pro-ultraspeed",
        ]
        .iter()
        .map(|id| RemoteModel {
            id: (*id).to_string(),
            ..Default::default()
        })
        .collect(),
        _ => Vec::new(),
    }
}

#[cfg(feature = "demo")]
fn default_conversations() -> Vec<AiConversationEntry> {
    let mut v = Vec::new();
    v.push(AiConversationEntry {
        chat: "林小雨".to_owned(),
        title: "周末拍照计划".to_owned(),
        updated: "11-20 14:02".to_owned(),
        requests: 9,
        current: true,
        ..Default::default()
    });
    v.push(AiConversationEntry {
        chat: "林小雨".to_owned(),
        title: "改签机票的退票规则".to_owned(),
        updated: "11-18 21:40".to_owned(),
        requests: 3,
        current: false,
        ..Default::default()
    });
    v.push(AiConversationEntry {
        chat: "前端交流群".to_owned(),
        title: "把这周的讨论总结一下".to_owned(),
        updated: "11-20 10:15".to_owned(),
        requests: 12,
        current: true,
        ..Default::default()
    });
    v.push(AiConversationEntry {
        chat: "前端交流群".to_owned(),
        title: "群里谁提过 vite 配置".to_owned(),
        updated: "11-19 16:33".to_owned(),
        requests: 4,
        current: false,
        ..Default::default()
    });
    v.push(AiConversationEntry {
        chat: "收藏夹".to_owned(),
        title: "整理我收藏的链接".to_owned(),
        updated: "11-17 09:08".to_owned(),
        requests: 5,
        current: true,
        ..Default::default()
    });
    v.push(AiConversationEntry {
        chat: "TDEEEG 官方群组".to_owned(),
        title: "新版本更新了什么".to_owned(),
        updated: "11-15 20:21".to_owned(),
        requests: 6,
        current: true,
        ..Default::default()
    });
    v
}

#[cfg(feature = "demo")]
fn default_tools() -> Vec<AiToolEntry> {
    let read = [
        (
            "get_recent_messages",
            "拉取某个聊天（或话题）最近的上下文消息",
        ),
        ("search_messages", "在聊天里搜索消息"),
        (
            "get_chat_info",
            "获取对话信息（标题、类型、未读数、我的权限）",
        ),
        (
            "get_user_info",
            "获取用户信息（昵称、用户名、简介、是否机器人）",
        ),
        ("read_image", "按本地路径读取一张图片并附到下一轮"),
        ("get_me", "获取当前登录账户的信息，用来区分「我」和「他人」"),
    ];
    let local = [("set_conversation_title", "给当前 AI 会话起一个标题")];
    let write = [
        ("send_message", "发送文本消息"),
        ("edit_message", "编辑消息文本"),
        ("delete_message", "删除消息"),
        ("call_tdlib_method", "直接调用任意 TDLib 方法"),
    ];
    let mut v: Vec<AiToolEntry> = read
        .iter()
        .map(|(name, desc)| AiToolEntry {
            name: (*name).to_owned(),
            desc: (*desc).to_owned(),
            kind: 0,
            enabled: true,
            needs_approval: false,
            skip_approval: false,
        })
        .collect();
    for (name, desc) in local.iter() {
        v.push(AiToolEntry {
            name: (*name).to_owned(),
            desc: (*desc).to_owned(),
            kind: 2,
            enabled: true,
            needs_approval: false,
            skip_approval: false,
        });
    }
    for (name, desc) in write.iter() {
        v.push(AiToolEntry {
            name: (*name).to_owned(),
            desc: (*desc).to_owned(),
            kind: 1,
            enabled: true,
            needs_approval: true,
            skip_approval: false,
        });
    }
    v
}
