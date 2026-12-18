//! AI 工具层：注册表 / schema / 参数校验 / 限额 / 审核摘要。
//!
//! 纯数据 + 纯函数，不依赖 App / TDLib / UI。实现体与分发在 `crate::ai::runtime`。
//! 注册表、参数、desc、限额；
//! desc 是模型协议的一部分，不要「顺手改写」。

use serde_json::{json, Map, Value};
use std::sync::OnceLock;

/// 发给模型的 MarkdownV2 用法说明（逐字）。
/// system prompt 与三个写工具的 desc/参数 desc 引用**同一个常量**，别再手写第二份。
pub const MARKDOWN_V2_GUIDE: &str = r#"这是 Telegram Bot API MarkdownV2（不是普通 Markdown）：粗体 *文字*、斜体 _文字_、下划线 __文字__、删除线 ~文字~、剧透 ||文字||、行内代码 `文字`、预格式 ```文字```、链接 [文字](https://…)、引用 > 文字。正文里 _ * [ ] ( ) ~ ` > # + - = | { } . ! 这些字符必须转义（写法：\. \- \( \! 等）。解析失败会直接报错、消息不会发出，所以发出前先确认标记成对、特殊字符已转义。"#;

/* ===================== 类型 ===================== */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    String,
    Number,
    Boolean,
    StringArray,
    NumberArray,
    Object,
}

impl ParamKind {
    /// JSON Schema 的 `type`
    pub fn json_type(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::StringArray | Self::NumberArray => "array",
            Self::Object => "object",
        }
    }

    /// 数组参数的元素类型（非数组 = None）
    pub fn item_type(self) -> Option<&'static str> {
        match self {
            Self::StringArray => Some("string"),
            Self::NumberArray => Some("number"),
            _ => None,
        }
    }
}

/// 一个工具参数
#[derive(Debug, Clone, Copy)]
pub struct ToolParam {
    pub name: &'static str,
    pub kind: ParamKind,
    pub required: bool,
    pub desc: &'static str,
    /// 数组 / 对象的入参规模上限；这两种类型必须声明
    pub max_items: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    /// 只读，无副作用，不需要审核
    Read,
    /// 会改聊天，**一律先过审核**
    Write,
    /// 本地元数据（如会话标题）：不碰 Telegram，不需要审核
    Local,
}

/// 写类工具的审核等级（展示在审核卡片上）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolRisk {
    Send,
    Modify,
    Destructive,
    Raw,
}

impl ToolRisk {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Modify => "modify",
            Self::Destructive => "destructive",
            Self::Raw => "raw",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ToolMeta {
    pub name: &'static str,
    pub kind: ToolKind,
    pub desc: &'static str,
    pub params: &'static [ToolParam],
    /// 返回值是列表 → 必须登记 TOOL_LIMITS 且带 limit 参数
    pub returns_list: bool,
    /// write 类必须为 true
    pub needs_approval: bool,
    pub risk: Option<ToolRisk>,
}

/// 一次返回条数的默认值与硬顶
#[derive(Debug, Clone, Copy)]
pub struct ToolLimit {
    pub def: usize,
    pub cap: usize,
}

/// TDLib 单次请求（getChatHistory / searchChatMessages）的硬上限，工具层按它切块分页
pub const TD_PAGE_MAX: usize = 100;

/* ===================== 构造辅助 ===================== */

fn leak_str(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn leak_params(v: Vec<ToolParam>) -> &'static [ToolParam] {
    let leaked: &'static [ToolParam] = Box::leak(v.into_boxed_slice());
    leaked
}

/// 把 MARKDOWN_V2_GUIDE 嵌进 desc（用模板字符串拼，这里运行时拼一次并泄漏）
fn md_desc(prefix: &str, suffix: &str) -> &'static str {
    leak_str(format!("{prefix}{MARKDOWN_V2_GUIDE}{suffix}"))
}

fn p(name: &'static str, kind: ParamKind, required: bool, desc: &'static str) -> ToolParam {
    ToolParam {
        name,
        kind,
        required,
        desc,
        max_items: None,
    }
}

fn p_max(
    name: &'static str,
    kind: ParamKind,
    required: bool,
    desc: &'static str,
    max_items: usize,
) -> ToolParam {
    ToolParam {
        name,
        kind,
        required,
        desc,
        max_items: Some(max_items),
    }
}

const LIMIT_DESC: &str = "返回条数上限（默认值与硬顶见 limits.ts）";
const CHAT_DESC: &str = "聊天 id（群 / 频道 / 私聊）";
const FULL_DESC: &str = "true = 返回 TDLib 原始完整对象（字段多、很长）；默认 false = 精简摘要";
const REASON_DESC: &str = "一句话说明为什么需要这个操作（审核卡片上展示给用户）";
const QUOTE_DESC: &str = "回复时只引用的原文片段（必须是原消息里连续的一段原文；不传 = 整条回复）";
const THREAD_READ_DESC: &str =
    "话题 / 线程 id；仅论坛话题、频道私信、评论线程有效，不在这三种场景就别传（不传 = 整个聊天）";
const THREAD_WRITE_DESC: &str =
    "发到哪个话题 / 线程（仅论坛话题、频道私信、评论线程；其余会话不要传）";

fn chat() -> ToolParam {
    p("chat_id", ParamKind::Number, true, CHAT_DESC)
}
fn full() -> ToolParam {
    p("full", ParamKind::Boolean, false, FULL_DESC)
}
fn reason() -> ToolParam {
    p("reason", ParamKind::String, true, REASON_DESC)
}
fn quote() -> ToolParam {
    p("quote", ParamKind::String, false, QUOTE_DESC)
}
fn thread_read() -> ToolParam {
    p("thread_id", ParamKind::Number, false, THREAD_READ_DESC)
}
fn thread_write() -> ToolParam {
    p("thread_id", ParamKind::Number, false, THREAD_WRITE_DESC)
}
/// 受限额表约束的条数上限参数
fn lim() -> ToolParam {
    p("limit", ParamKind::Number, false, LIMIT_DESC)
}
/// 正文（MarkdownV2）：desc 里嵌 MARKDOWN_V2_GUIDE
fn md_text() -> ToolParam {
    ToolParam {
        name: "text",
        kind: ParamKind::String,
        required: true,
        desc: md_desc("正文（按 ", "）"),
        max_items: None,
    }
}

/* ===================== 限额表 ===================== */

static TOOL_LIMITS: &[(&str, ToolLimit)] = &[
    ("get_recent_messages", ToolLimit { def: 50, cap: 200 }),
    ("get_visible_messages", ToolLimit { def: 30, cap: 100 }),
    ("get_reply_chain", ToolLimit { def: 50, cap: 200 }),
    ("search_messages", ToolLimit { def: 30, cap: 100 }),
    ("get_members", ToolLimit { def: 100, cap: 500 }),
];

pub fn tool_limit(tool: &str) -> Option<&'static ToolLimit> {
    TOOL_LIMITS.iter().find(|(n, _)| *n == tool).map(|(_, s)| s)
}

/* ===================== 注册表 ===================== */

fn build_tools() -> Vec<ToolMeta> {
    vec![
        ToolMeta {
            name: "get_recent_messages",
            kind: ToolKind::Read,
            returns_list: true,
            needs_approval: false,
            risk: None,
            desc: "拉取某个聊天（或话题）最近的上下文消息",
            params: leak_params(vec![
                chat(),
                thread_read(),
                p("before_message_id", ParamKind::Number, false, "从这个消息 id 往前翻（分页用）"),
                lim(),
            ]),
        },
        ToolMeta {
            name: "get_visible_messages",
            kind: ToolKind::Read,
            returns_list: true,
            needs_approval: false,
            risk: None,
            desc: "获取用户当前屏幕上可见的消息 id（正在看的那个聊天、那个滚动位置；按时间升序，相册只给首条 id）。用户说「这条 / 屏幕上这个 / 我正在看的」时用它定位；只给 id，内容再用 get_message 取",
            params: leak_params(vec![lim()]),
        },
        ToolMeta {
            name: "get_link_previews",
            kind: ToolKind::Read,
            returns_list: false,
            needs_approval: false,
            risk: None,
            desc: "读取若干条消息里已抓好的链接预览（TDLib 的 link_preview）：标题、简介、站点名、作者、原始 / 展示 URL，以及预览媒体的类型与动画信息（GIF / 视频的时长与宽高、贴纸格式、视频消息…）。正文里只有 URL、看不到预览内容时用它；没有预览的消息 id 列在 no_preview 里",
            params: leak_params(vec![
                chat(),
                p_max("message_ids", ParamKind::NumberArray, true, "要读的消息 id，最多 10 条", 10),
            ]),
        },
        ToolMeta {
            name: "get_chat_by_username",
            kind: ToolKind::Read,
            returns_list: false,
            needs_approval: false,
            risk: None,
            desc: "用 @用户名 查出它对应的对话（用户 / 群 / 频道）并返回详细信息：对话 id、标题、类型、是否频道、动态头像、简介、成员 / 管理员数、邀请链接、关联群、历史可见性；私聊额外给该用户的用户名、简介、是否机器人 / premium。用户名可以带或不带 @",
            params: leak_params(vec![p(
                "username",
                ParamKind::String,
                true,
                "公开用户名，如 telegram 或 @telegram",
            )]),
        },
        ToolMeta {
            name: "get_message",
            kind: ToolKind::Read,
            returns_list: false,
            needs_approval: false,
            risk: None,
            desc: "读取单条消息；消息里的照片 / 贴纸 / 动图 / 图片文档若已下载到本地，会在 image_paths 里给出本地文件路径，可直接交给 read_image 看内容（tgs 贴纸与未下载的文件不会出现在里面）",
            params: leak_params(vec![chat(), p("message_id", ParamKind::Number, true, "消息 id")]),
        },
        ToolMeta {
            name: "get_reply_chain",
            kind: ToolKind::Read,
            returns_list: true,
            needs_approval: false,
            risk: None,
            desc: "读取某条消息的回复链 / 评论串",
            params: leak_params(vec![
                chat(),
                p("message_id", ParamKind::Number, true, "消息 id"),
                lim(),
            ]),
        },
        ToolMeta {
            name: "search_messages",
            kind: ToolKind::Read,
            returns_list: true,
            needs_approval: false,
            risk: None,
            desc: "在聊天里搜索消息",
            params: leak_params(vec![
                chat(),
                p("query", ParamKind::String, true, "搜索词"),
                p("sender", ParamKind::String, false, "发送者筛选（数字用户 id）"),
                lim(),
            ]),
        },
        ToolMeta {
            name: "get_chat_info",
            kind: ToolKind::Read,
            returns_list: false,
            needs_approval: false,
            risk: None,
            desc: "获取对话信息（标题、类型、未读数、我的权限、是否受保护等）；full=true 返回 TDLib 原始完整对话对象",
            params: leak_params(vec![chat(), full()]),
        },
        ToolMeta {
            name: "get_group_info",
            kind: ToolKind::Read,
            returns_list: false,
            needs_approval: false,
            risk: None,
            desc: "获取群聊信息（简介、成员数、管理员、邀请链接、历史可见性）；full=true 返回 TDLib 原始完整群对象与 FullInfo",
            params: leak_params(vec![chat(), full()]),
        },
        ToolMeta {
            name: "get_user_info",
            kind: ToolKind::Read,
            returns_list: false,
            needs_approval: false,
            risk: None,
            desc: "获取用户信息（昵称、用户名、简介性字段、是否联系人、是否机器人、是否 premium）；full=true 返回 TDLib 原始完整用户对象与 FullInfo",
            params: leak_params(vec![p("user_id", ParamKind::Number, true, "用户 id"), full()]),
        },
        ToolMeta {
            name: "get_me",
            kind: ToolKind::Read,
            returns_list: false,
            needs_approval: false,
            risk: None,
            desc: "获取当前登录账户（我自己）的信息：用户 id、昵称、用户名、账户类型、是否 premium。**用来区分「我」和「他人」**：消息只有自己发的才带 outgoing=true（含马甲身份），拿这里的 my_sender_id（user:<id>）和消息的 sender_id 比就知道是不是本人发的。full=true 返回 TDLib 原始完整用户对象与 FullInfo",
            params: leak_params(vec![full()]),
        },
        ToolMeta {
            name: "get_members",
            kind: ToolKind::Read,
            returns_list: true,
            needs_approval: false,
            risk: None,
            desc: "获取成员列表",
            params: leak_params(vec![
                chat(),
                p("offset", ParamKind::Number, false, "从第几个成员开始（分页用）"),
                lim(),
            ]),
        },
        ToolMeta {
            name: "get_member_rights",
            kind: ToolKind::Read,
            returns_list: false,
            needs_approval: false,
            risk: None,
            desc: "获取某个成员在该聊天里的身份与权限（不传 member_id = 我自己）",
            params: leak_params(vec![
                chat(),
                p("member_id", ParamKind::Number, false, "成员 id；不传 = 当前登录账户"),
            ]),
        },
        ToolMeta {
            name: "web_search",
            kind: ToolKind::Read,
            returns_list: false,
            needs_approval: false,
            risk: None,
            desc: "联网搜索公开网页（DeepSeek 走自己的搜索接口；其他供应商要么在设置「AI 工具」里配搜索接口，要么支持服务端 web_search）",
            params: leak_params(vec![p("query", ParamKind::String, true, "搜索词")]),
        },
        ToolMeta {
            name: "read_image",
            kind: ToolKind::Read,
            returns_list: false,
            needs_approval: false,
            risk: None,
            desc: "按本地路径读取一张图片：长边超过 720 压缩到 720、质量 80%，转换后的图片会作为一条独立的图片消息直接附上（工具结果只回路径与尺寸，不含 base64），下一轮就能看到画面。支持 jpg / jpeg / png / webp / gif / bmp / webm / mp4 / m4v / mov；动图（webm / mp4 / gif / webp 等）一律只取首帧；tgs 动画贴纸不支持。路径一般来自 get_message 的 image_paths",
            params: leak_params(vec![p(
                "path",
                ParamKind::String,
                true,
                "本地图片文件的绝对路径（聊天里已下载的图片 / 动图 / 贴纸文件路径）",
            )]),
        },
        ToolMeta {
            name: "load_skill",
            kind: ToolKind::Read,
            returns_list: false,
            needs_approval: false,
            risk: None,
            desc: "读取一个已启用的技能 Markdown 全文。系统提示里会列出可用技能的名字与说明；需要按某技能执行任务时先调用它，再照技能内容操作",
            params: leak_params(vec![p(
                "name",
                ParamKind::String,
                true,
                "技能名（系统提示里列出的名字）",
            )]),
        },
        ToolMeta {
            name: "set_conversation_title",
            kind: ToolKind::Local,
            returns_list: false,
            needs_approval: false,
            risk: None,
            desc: "给当前 AI 会话起一个简短标题（概括这次会话在聊什么）。新会话的第一条消息里先调一次；标题已经合适就别再改",
            params: leak_params(vec![
                chat(),
                p("title", ParamKind::String, true, "标题：不超过 12 个字的短语，不要引号、句号、换行"),
            ]),
        },
        ToolMeta {
            name: "send_message",
            kind: ToolKind::Write,
            returns_list: false,
            needs_approval: true,
            risk: Some(ToolRisk::Send),
            desc: md_desc("发送文本消息（正文按 ", "；可回复 / 引用某条消息、可发到指定话题）"),
            params: leak_params(vec![
                chat(),
                md_text(),
                p("reply_to_message_id", ParamKind::Number, false, "回复哪条消息"),
                quote(),
                thread_write(),
                reason(),
            ]),
        },
        ToolMeta {
            name: "send_media",
            kind: ToolKind::Write,
            returns_list: false,
            needs_approval: true,
            risk: Some(ToolRisk::Send),
            desc: md_desc(
                "发送本地媒体文件（图片 / 视频 / GIF / 音乐 / 任意文件，可带描述、可回复 / 引用某条消息；描述按 ",
                "）",
            ),
            params: leak_params(vec![
                chat(),
                p_max(
                    "files",
                    ParamKind::StringArray,
                    true,
                    "本地文件的绝对路径，最多 10 个（同类型的多个会自动组成相册）",
                    10,
                ),
                p("caption", ParamKind::String, false, "媒体描述（相册时挂在最后一条上；按 MarkdownV2 解析）"),
                p("reply_to_message_id", ParamKind::Number, false, "回复哪条消息"),
                quote(),
                thread_write(),
                reason(),
            ]),
        },
        ToolMeta {
            name: "edit_message",
            kind: ToolKind::Write,
            returns_list: false,
            needs_approval: true,
            risk: Some(ToolRisk::Modify),
            desc: md_desc("编辑消息文本（正文按 ", "）"),
            params: leak_params(vec![
                chat(),
                p("message_id", ParamKind::Number, true, "要编辑的消息 id"),
                md_text(),
                reason(),
            ]),
        },
        ToolMeta {
            name: "delete_message",
            kind: ToolKind::Write,
            returns_list: false,
            needs_approval: true,
            risk: Some(ToolRisk::Destructive),
            desc: "删除消息",
            params: leak_params(vec![
                chat(),
                p("message_id", ParamKind::Number, true, "要删除的消息 id"),
                p("revoke", ParamKind::Boolean, false, "true = 对所有人撤回（默认）"),
                reason(),
            ]),
        },
        ToolMeta {
            name: "ban_member",
            kind: ToolKind::Write,
            returns_list: false,
            needs_approval: true,
            risk: Some(ToolRisk::Destructive),
            desc: "封禁成员（只封禁，不会删除该成员的历史消息；要删消息请让用户自己在消息菜单里操作）",
            params: leak_params(vec![
                chat(),
                p("member_id", ParamKind::Number, true, "要封禁的用户 id"),
                p("until_date", ParamKind::Number, false, "解封时间（Unix 秒）；不传 = 永久"),
                reason(),
            ]),
        },
        ToolMeta {
            name: "call_tdlib_method",
            kind: ToolKind::Write,
            returns_list: false,
            needs_approval: true,
            risk: Some(ToolRisk::Raw),
            desc: "直接调用任意 TDLib 方法（没封装到的能力走这里；返回原样结果）",
            params: leak_params(vec![
                p("method", ParamKind::String, true, "TDLib 方法名，如 getChatMembers"),
                p_max("params", ParamKind::Object, true, "方法参数对象（除 _ 之外的字段）", 24),
                reason(),
            ]),
        },
    ]
}

/// 全部工具（注册顺序稳定）
pub fn all_tools() -> &'static [ToolMeta] {
    static TABLE: OnceLock<&'static [ToolMeta]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let v = build_tools();
        let leaked: &'static [ToolMeta] = Box::leak(v.into_boxed_slice());
        leaked
    })
}

/// 按名取工具元数据；不存在返回 None
pub fn get_tool(name: &str) -> Option<&'static ToolMeta> {
    all_tools().iter().find(|t| t.name == name)
}

pub fn tool_names() -> Vec<&'static str> {
    all_tools().iter().map(|t| t.name).collect()
}

/// 只读问答可用的工具子集
pub fn readonly_names() -> Vec<&'static str> {
    all_tools()
        .iter()
        .filter(|t| matches!(t.kind, ToolKind::Read | ToolKind::Local))
        .map(|t| t.name)
        .collect()
}

/* ===================== schema ===================== */

fn param_schema(tool: &str, param: &ToolParam) -> Value {
    let mut s = json!({ "type": param.kind.json_type(), "description": param.desc });
    if let Some(item) = param.kind.item_type() {
        s["items"] = json!({ "type": item });
    }
    if matches!(param.kind, ParamKind::Object) {
        s["additionalProperties"] = json!(true);
    }
    if let Some(max) = param.max_items {
        s["maxItems"] = json!(max);
    }
    // limit 的上下界与默认值取自限额表，模型看到的默认值 / 硬顶和 clamp_limit 完全一致
    if param.name == "limit" {
        if let Some(spec) = tool_limit(tool) {
            s["minimum"] = json!(1);
            s["maximum"] = json!(spec.cap);
            s["default"] = json!(spec.def);
        }
    }
    s
}

fn to_def(meta: &ToolMeta) -> Value {
    let mut props = Map::new();
    for param in meta.params {
        props.insert(param.name.to_string(), param_schema(meta.name, param));
    }
    let required: Vec<Value> = meta
        .params
        .iter()
        .filter(|p| p.required)
        .map(|p| Value::String(p.name.to_string()))
        .collect();
    let mut parameters = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": Value::Object(props),
    });
    if !required.is_empty() {
        parameters["required"] = Value::Array(required);
    }
    json!({
        "type": "function",
        "function": {
            "name": meta.name,
            "description": meta.desc,
            "parameters": parameters,
        }
    })
}

/// 按名生成标准 function-calling 定义（顺序跟随入参；未知名字静默跳过）
pub fn tools_schema(names: &[&str]) -> Vec<Value> {
    names
        .iter()
        .filter_map(|n| get_tool(n))
        .map(to_def)
        .collect()
}

/* ===================== 参数校验 ===================== */

fn type_ok(kind: ParamKind, v: &Value) -> bool {
    match kind {
        ParamKind::String => v.is_string(),
        ParamKind::Number => v.is_number(),
        ParamKind::Boolean => v.is_boolean(),
        ParamKind::StringArray => v
            .as_array()
            .map(|a| a.iter().all(Value::is_string))
            .unwrap_or(false),
        ParamKind::NumberArray => v
            .as_array()
            .map(|a| a.iter().all(Value::is_number))
            .unwrap_or(false),
        ParamKind::Object => v.is_object(),
    }
}

fn json_type_of(v: &Value) -> &'static str {
    if v.is_string() {
        "string"
    } else if v.is_number() {
        "number"
    } else if v.is_boolean() {
        "boolean"
    } else if v.is_array() {
        "array"
    } else if v.is_object() {
        "object"
    } else {
        "null"
    }
}

/// 参数校验：返回逐条可读的问题（空 = 合法）；未声明的参数一律拒绝，防止模型瞎编
pub fn validate_args(meta: &ToolMeta, args: &Map<String, Value>) -> Vec<String> {
    let mut issues = Vec::new();
    for key in args.keys() {
        if !meta.params.iter().any(|p| p.name == key) {
            issues.push(format!("未声明的参数 {key}"));
        }
    }
    for param in meta.params {
        let value = args.get(param.name);
        match value {
            None | Some(Value::Null) => {
                if param.required {
                    issues.push(format!("缺少必填参数 {}", param.name));
                }
                continue;
            }
            Some(_) => {}
        }
        // 上面 match 已挡掉 None / Null：这里用 let else 兜底（H12）。
        let Some(v) = value else {
            continue;
        };
        if !type_ok(param.kind, v) {
            issues.push(format!(
                "参数 {} 期望 {}，实际 {}",
                param.name,
                param.kind.json_type(),
                json_type_of(v)
            ));
            continue;
        }
        if let (Some(max), Some(arr)) = (param.max_items, v.as_array()) {
            if arr.len() > max {
                issues.push(format!(
                    "参数 {} 最多 {max} 项，实际 {} 项",
                    param.name,
                    arr.len()
                ));
            }
        }
    }
    issues
}

/* ===================== 调用解析 ===================== */

fn parse_args_value(raw: Option<&Value>) -> Result<Map<String, Value>, String> {
    match raw {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(Map::new());
            }
            let parsed: Value = serde_json::from_str(trimmed)
                .map_err(|e| format!("arguments 不是合法 JSON：{e}"))?;
            match parsed {
                Value::Object(m) => Ok(m),
                _ => Err("arguments 解析后不是 JSON 对象".to_string()),
            }
        }
        Some(Value::Object(m)) => Ok(m.clone()),
        Some(_) => Err("arguments 不是对象".to_string()),
    }
}

/// 解析模型发来的工具调用 → (id, name, args)。
/// 支持三种形状：OpenAI 的 function.arguments（字符串）、Anthropic 的 input（对象）、
/// MCP / 简易调用的 arguments（对象）。
pub fn parse_tool_call(raw: &Value) -> Result<(String, String, Map<String, Value>), String> {
    let outer = raw.as_object().ok_or("工具调用不是对象")?;
    let func = outer.get("function").and_then(Value::as_object);
    let name = outer
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            func.and_then(|f| f.get("name"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    if name.is_empty() {
        return Err("工具调用缺少 name".to_string());
    }
    let raw_args = match func.and_then(|f| f.get("arguments")) {
        Some(v) => Some(v),
        None => outer.get("input").or_else(|| outer.get("arguments")),
    };
    let args = parse_args_value(raw_args)?;
    let id = outer
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Ok((id, name, args))
}

/* ===================== 限额 ===================== */

/// 归一化 limit：None / 0 → 默认值；超过硬顶 → 硬顶（并补 limit_clamped 警告）。
pub fn clamp_limit(tool: &str, raw: Option<usize>) -> (usize, Vec<String>) {
    let Some(spec) = tool_limit(tool) else {
        // 未登记的工具（内部误用）：至少不退化成 0，也不 panic
        return (raw.unwrap_or(1).max(1), Vec::new());
    };
    match raw {
        None | Some(0) => (spec.def, Vec::new()),
        Some(n) if n > spec.cap => (spec.cap, vec!["limit_clamped".to_string()]),
        Some(n) => (n, Vec::new()),
    }
}

/// 把总条数切成每次 ≤ TD_PAGE_MAX 的请求大小。0 → []（一次都不发）、101 → [100,1]
pub fn page_sizes(total: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut left = total;
    while left > 0 {
        out.push(left.min(TD_PAGE_MAX));
        left = left.saturating_sub(TD_PAGE_MAX);
    }
    out
}

/* ===================== token 估算 ===================== */

/// 是否按「CJK 一个字 ≈ 一个 token」估算的字符
fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{3000}'..='\u{303F}'
        | '\u{3040}'..='\u{30FF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{AC00}'..='\u{D7AF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FE30}'..='\u{FE4F}'
        | '\u{FF00}'..='\u{FFEF}'
        | '\u{20000}'..='\u{2FA1F}')
}

/// 把文本拆成 (CJK 字符数, 其余字符数)；token 估算 = cjk + ceil(other/4)
pub fn estimate_tokens_cjk(text: &str) -> (u64, u64) {
    let mut cjk = 0u64;
    let mut other = 0u64;
    for c in text.chars() {
        if is_cjk(c) {
            cjk += 1;
        } else {
            other += 1;
        }
    }
    (cjk, other)
}

/// 按上面两个计数折成 token（向上取整）
pub fn estimate_tokens(cjk: u64, other: u64) -> u64 {
    cjk + other.div_ceil(4)
}

/* ===================== 审核摘要 ===================== */

fn short_text(raw: Option<&Value>, max: usize) -> String {
    let s = match raw {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => serde_json::to_string(v).unwrap_or_default(),
    };
    truncate(&s, max)
}

fn truncate(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max).collect();
    format!("{head}…")
}

/// 审核卡片上的对话称呼：有标题用「标题」，否则 #id
fn chat_label(id: Option<i64>, chat_name: &dyn Fn(i64) -> Option<String>) -> String {
    let Some(id) = id else {
        return "#undefined".to_string();
    };
    match chat_name(id) {
        Some(t) if !t.trim().is_empty() => format!("「{}」", t.trim()),
        _ => format!("#{id}"),
    }
}

fn unix_to_iso(unix: i64) -> String {
    // Howard Hinnant 的 civil_from_days（不引 chrono，只要一个 ISO-8601 UTC）
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let (h, mi, se) = (secs / 3_600, (secs % 3_600) / 60, secs % 60);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{se:02}.000Z")
}

/// 审核卡片上的人话摘要（各工具 summary 的逐字格式）。
/// chat_name: 按 chat_id 取标题（取不到就显示 #id）；未知工具 / 没有摘要定义的工具退回工具名。
pub fn summary(
    meta: &ToolMeta,
    args: &Map<String, Value>,
    chat_name: &dyn Fn(i64) -> Option<String>,
) -> String {
    let chat = || chat_label(args.get("chat_id").and_then(Value::as_i64), chat_name);
    match meta.name {
        "send_message" => {
            let mut s = format!(
                "在聊天 {} 发送消息：「{}」",
                chat(),
                short_text(args.get("text"), 40)
            );
            if let Some(rid) = args.get("reply_to_message_id").and_then(Value::as_i64) {
                if rid > 0 {
                    s.push_str(&format!("（回复 {rid}"));
                    if let Some(q) = args.get("quote").and_then(Value::as_str) {
                        if !q.is_empty() {
                            s.push_str(&format!("，引用「{}」", truncate(q, 40)));
                        }
                    }
                    s.push('）');
                }
            }
            s
        }
        "send_media" => {
            let n = args
                .get("files")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
            let mut s = format!("在聊天 {} 发送 {n} 个媒体文件", chat());
            if let Some(cap) = args.get("caption").and_then(Value::as_str) {
                if !cap.is_empty() {
                    s.push_str(&format!("（描述：「{}」）", truncate(cap, 40)));
                }
            }
            if let Some(rid) = args.get("reply_to_message_id").and_then(Value::as_i64) {
                if rid > 0 {
                    s.push_str(&format!("（回复 {rid}）"));
                }
            }
            s
        }
        "edit_message" => format!(
            "把聊天 {} 的消息 {} 改成：「{}」",
            chat(),
            args.get("message_id").and_then(Value::as_i64).unwrap_or(0),
            short_text(args.get("text"), 40)
        ),
        "delete_message" => {
            let revoke = !matches!(args.get("revoke"), Some(Value::Bool(false)));
            format!(
                "删除聊天 {} 的消息 {}{}",
                chat(),
                args.get("message_id").and_then(Value::as_i64).unwrap_or(0),
                if revoke {
                    "（对所有人撤回）"
                } else {
                    "（只删自己这边）"
                }
            )
        }
        "ban_member" => {
            let member = args.get("member_id").and_then(Value::as_i64).unwrap_or(0);
            let until = args.get("until_date").and_then(Value::as_i64).unwrap_or(0);
            let when = if until > 0 {
                format!("（至 {}）", unix_to_iso(until))
            } else {
                "（永久）".to_string()
            };
            format!("在聊天 {} 封禁用户 {member}{when}（不删除其消息）", chat())
        }
        "call_tdlib_method" => format!(
            "直接调用 TDLib 方法 {}：{}",
            args.get("method").and_then(Value::as_str).unwrap_or(""),
            short_text(args.get("params"), 80)
        ),
        _ => meta.name.to_string(),
    }
}

/* ===================== 工具产出 ===================== */

/// 工具产出：裸 OK / 结构化结果 / 结构化错误
#[derive(Debug, Clone)]
pub enum ToolReply {
    /// 成功且不回内容（裸字符串 ToolRawReply）
    Ok,
    /// 结果信封或任意 JSON
    Result(Value),
    Error {
        code: &'static str,
        message: String,
        issues: Vec<String>,
    },
}

impl ToolReply {
    pub fn err(code: &'static str, message: impl Into<String>) -> Self {
        Self::Error {
            code,
            message: message.into(),
            issues: Vec::new(),
        }
    }

    pub fn err_with_issues(
        code: &'static str,
        message: impl Into<String>,
        issues: Vec<String>,
    ) -> Self {
        Self::Error {
            code,
            message: message.into(),
            issues,
        }
    }
}

/// 回填给模型的 tool 消息正文：裸 OK 原样，其余 JSON（含错误信封 {tool, error:{...}}）
pub fn reply_text(tool: &str, reply: &ToolReply) -> String {
    match reply {
        ToolReply::Ok => "OK".to_string(),
        ToolReply::Result(v) => serde_json::to_string(v).unwrap_or_else(|_| "{}".to_string()),
        ToolReply::Error {
            code,
            message,
            issues,
        } => {
            let mut error = json!({ "code": code, "message": message });
            if !issues.is_empty() {
                error["issues"] = json!(issues);
            }
            serde_json::to_string(&json!({ "tool": tool, "error": error })).unwrap_or_else(|_| {
                "{\"error\":{\"code\":\"internal\",\"message\":\"序列化失败\"}}".to_string()
            })
        }
    }
}

pub fn is_error(reply: &ToolReply) -> bool {
    matches!(reply, ToolReply::Error { .. })
}

/* ===================== 测试 ===================== */

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn registry_has_all_web_tools() {
        let names = tool_names();
        assert_eq!(names.len(), 23, "22 个 web 对齐工具 + 自有 load_skill");
        for n in [
            "get_recent_messages",
            "get_visible_messages",
            "get_link_previews",
            "get_chat_by_username",
            "get_message",
            "get_reply_chain",
            "search_messages",
            "get_chat_info",
            "get_group_info",
            "get_user_info",
            "get_me",
            "get_members",
            "get_member_rights",
            "web_search",
            "read_image",
            "load_skill",
            "set_conversation_title",
            "send_message",
            "send_media",
            "edit_message",
            "delete_message",
            "ban_member",
            "call_tdlib_method",
        ] {
            assert!(get_tool(n).is_some(), "缺少工具 {n}");
        }
        for t in all_tools().iter().filter(|t| t.kind == ToolKind::Write) {
            assert!(t.needs_approval, "{} 是写工具但没标 needs_approval", t.name);
            assert!(t.risk.is_some(), "{} 缺少 risk", t.name);
            assert!(
                t.params.iter().any(|p| p.name == "reason" && p.required),
                "{} 缺少必填 reason",
                t.name
            );
        }
        for t in all_tools().iter().filter(|t| t.returns_list) {
            assert!(tool_limit(t.name).is_some(), "{} 未登记限额", t.name);
        }
        let ro = readonly_names();
        assert!(ro.contains(&"web_search") && ro.contains(&"set_conversation_title"));
        assert!(!ro.contains(&"send_message"));
    }

    #[test]
    fn schema_required_and_limit_bounds() {
        let s = &tools_schema(&["get_recent_messages"])[0];
        assert_eq!(s["type"], "function");
        assert_eq!(s["function"]["name"], "get_recent_messages");
        let params = &s["function"]["parameters"];
        assert_eq!(params["type"], "object");
        assert_eq!(params["additionalProperties"], false);
        let required = params["required"].as_array().unwrap();
        assert_eq!(required.len(), 1);
        assert_eq!(required[0], "chat_id");
        let limit = &params["properties"]["limit"];
        assert_eq!(limit["type"], "number");
        assert_eq!(limit["minimum"], 1);
        assert_eq!(limit["maximum"], 200);
        assert_eq!(limit["default"], 50);
        assert_eq!(params["properties"]["thread_id"]["type"], "number");
    }

    #[test]
    fn schema_array_params_carry_items_and_max_items() {
        let s = &tools_schema(&["get_link_previews"])[0];
        let ids = &s["function"]["parameters"]["properties"]["message_ids"];
        assert_eq!(ids["type"], "array");
        assert_eq!(ids["items"]["type"], "number");
        assert_eq!(ids["maxItems"], 10);
        let s = &tools_schema(&["call_tdlib_method"])[0];
        let p = &s["function"]["parameters"]["properties"]["params"];
        assert_eq!(p["type"], "object");
        assert_eq!(p["additionalProperties"], true);
        assert_eq!(p["maxItems"], 24);
        assert!(tools_schema(&["nope"]).is_empty());
    }

    #[test]
    fn markdown_guide_is_wired_into_write_tools() {
        for name in ["send_message", "send_media", "edit_message"] {
            let meta = get_tool(name).unwrap();
            assert!(
                meta.desc.contains(MARKDOWN_V2_GUIDE),
                "{name} 的 desc 里应内嵌 MARKDOWN_V2_GUIDE"
            );
        }
        let text = get_tool("send_message")
            .unwrap()
            .params
            .iter()
            .find(|p| p.name == "text")
            .unwrap();
        assert!(text.desc.contains(MARKDOWN_V2_GUIDE));
        assert!(MARKDOWN_V2_GUIDE.contains("\\."));
    }

    #[test]
    fn validate_rejects_undeclared_param() {
        let meta = get_tool("get_message").unwrap();
        let bad = args(json!({ "chat_id": 1, "message_id": 2, "oops": 3 }));
        let issues = validate_args(meta, &bad);
        assert_eq!(issues.len(), 1);
        assert!(issues[0].contains("未声明的参数 oops"), "{:?}", issues);

        let ok = args(json!({ "chat_id": 1, "message_id": 2 }));
        assert!(validate_args(meta, &ok).is_empty());

        let missing = args(json!({ "chat_id": 1 }));
        assert!(validate_args(meta, &missing)[0].contains("缺少必填参数 message_id"));

        let wrong = args(json!({ "chat_id": "1", "message_id": 2 }));
        assert!(validate_args(meta, &wrong)[0].contains("参数 chat_id 期望 number，实际 string"));

        let meta = get_tool("get_link_previews").unwrap();
        let too_many = args(json!({ "chat_id": 1, "message_ids": (0..11).collect::<Vec<i64>>() }));
        let issues = validate_args(meta, &too_many);
        assert!(issues[0].contains("最多 10 项，实际 11 项"), "{:?}", issues);

        let bad_items = args(json!({ "chat_id": 1, "message_ids": ["x"] }));
        assert!(validate_args(meta, &bad_items)[0].contains("期望 array，实际 array"));
    }

    #[test]
    fn clamp_limit_clamps_and_warns() {
        assert_eq!(clamp_limit("get_members", None), (100, vec![]));
        assert_eq!(clamp_limit("get_recent_messages", Some(0)), (50, vec![]));
        assert_eq!(clamp_limit("get_recent_messages", Some(42)), (42, vec![]));
        let (n, w) = clamp_limit("get_members", Some(999));
        assert_eq!(n, 500);
        assert_eq!(w, vec!["limit_clamped".to_string()]);
        assert_eq!(
            clamp_limit("get_members", Some(500)).1,
            Vec::<String>::new()
        );
    }

    #[test]
    fn page_sizes_split_by_td_page_max() {
        assert_eq!(page_sizes(0), Vec::<usize>::new());
        assert_eq!(page_sizes(1), vec![1]);
        assert_eq!(page_sizes(100), vec![100]);
        assert_eq!(page_sizes(101), vec![100, 1]);
        assert_eq!(page_sizes(200), vec![100, 100]);
        assert_eq!(page_sizes(250), vec![100, 100, 50]);
    }

    #[test]
    fn parse_tool_call_accepts_three_shapes() {
        let raw = json!({
            "id": "call_1", "type": "function",
            "function": { "name": "get_chats", "arguments": "{\"limit\":5}" }
        });
        let (id, name, a) = parse_tool_call(&raw).unwrap();
        assert_eq!(id, "call_1");
        assert_eq!(name, "get_chats");
        assert_eq!(a["limit"], 5);

        let raw = json!({ "type": "tool_use", "id": "toolu_1", "name": "get_message", "input": { "chat_id": 1, "message_id": 2 } });
        let (id, name, a) = parse_tool_call(&raw).unwrap();
        assert_eq!(id, "toolu_1");
        assert_eq!(name, "get_message");
        assert_eq!(a["message_id"], 2);

        let raw = json!({ "name": "get_me", "arguments": {} });
        let (id, name, a) = parse_tool_call(&raw).unwrap();
        assert_eq!(id, "");
        assert_eq!(name, "get_me");
        assert!(a.is_empty());

        let raw = json!({ "id": "c", "function": { "name": "get_me", "arguments": "" } });
        assert!(parse_tool_call(&raw).unwrap().2.is_empty());

        assert!(parse_tool_call(&json!({ "id": "x" }))
            .unwrap_err()
            .contains("缺少 name"));
        assert!(parse_tool_call(&json!("x"))
            .unwrap_err()
            .contains("不是对象"));
        let raw = json!({ "name": "t", "arguments": "not json" });
        assert!(parse_tool_call(&raw).unwrap_err().contains("不是合法 JSON"));
        let raw = json!({ "name": "t", "function": { "arguments": "[1,2]" } });
        assert!(parse_tool_call(&raw)
            .unwrap_err()
            .contains("不是 JSON 对象"));
    }

    #[test]
    fn summary_matches_web_wording() {
        let name = |id: i64| {
            if id == -100123 {
                Some("测试群".to_string())
            } else {
                None
            }
        };
        let meta = get_tool("send_message").unwrap();
        let a = args(
            json!({ "chat_id": -100123, "text": "收到", "reply_to_message_id": 88, "quote": "原文", "reason": "r" }),
        );
        assert_eq!(
            summary(meta, &a, &name),
            "在聊天 「测试群」 发送消息：「收到」（回复 88，引用「原文」）"
        );
        let a = args(json!({ "chat_id": 5, "text": "hi" }));
        assert_eq!(summary(meta, &a, &name), "在聊天 #5 发送消息：「hi」");

        let meta = get_tool("send_media").unwrap();
        let a = args(json!({ "chat_id": 5, "files": ["a.jpg", "b.jpg"], "caption": "看图" }));
        assert_eq!(
            summary(meta, &a, &name),
            "在聊天 #5 发送 2 个媒体文件（描述：「看图」）"
        );

        let meta = get_tool("delete_message").unwrap();
        let a = args(json!({ "chat_id": 5, "message_id": 9, "revoke": false }));
        assert_eq!(
            summary(meta, &a, &name),
            "删除聊天 #5 的消息 9（只删自己这边）"
        );
        let a = args(json!({ "chat_id": 5, "message_id": 9 }));
        assert_eq!(
            summary(meta, &a, &name),
            "删除聊天 #5 的消息 9（对所有人撤回）"
        );

        let meta = get_tool("edit_message").unwrap();
        let a = args(json!({ "chat_id": 5, "message_id": 9, "text": "新正文" }));
        assert_eq!(
            summary(meta, &a, &name),
            "把聊天 #5 的消息 9 改成：「新正文」"
        );

        let meta = get_tool("ban_member").unwrap();
        let a = args(json!({ "chat_id": 5, "member_id": 42 }));
        assert_eq!(
            summary(meta, &a, &name),
            "在聊天 #5 封禁用户 42（永久）（不删除其消息）"
        );
        let a = args(json!({ "chat_id": 5, "member_id": 42, "until_date": 1767225600 }));
        assert_eq!(
            summary(meta, &a, &name),
            "在聊天 #5 封禁用户 42（至 2026-01-01T00:00:00.000Z）（不删除其消息）"
        );

        let meta = get_tool("call_tdlib_method").unwrap();
        let a = args(json!({ "method": "getChatMembers", "params": { "chat_id": 5 } }));
        assert!(summary(meta, &a, &name)
            .starts_with("直接调用 TDLib 方法 getChatMembers：{\"chat_id\":5}"));

        let meta = get_tool("get_me").unwrap();
        assert_eq!(summary(meta, &args(json!({})), &name), "get_me");

        let long = "啊".repeat(60);
        let a = args(json!({ "chat_id": 5, "text": long }));
        let s = summary(get_tool("send_message").unwrap(), &a, &name);
        assert!(s.contains(&format!("{}…", "啊".repeat(40))), "{s}");
    }

    #[test]
    fn reply_text_and_error_envelope() {
        assert_eq!(reply_text("set_conversation_title", &ToolReply::Ok), "OK");
        assert_eq!(
            reply_text("get_me", &ToolReply::Result(json!({"user_id": 1}))),
            "{\"user_id\":1}"
        );
        let e = ToolReply::err_with_issues(
            "invalid_args",
            "参数不合法：x",
            vec!["缺少必填参数 y".to_string()],
        );
        assert!(is_error(&e));
        let text = reply_text("get_me", &e);
        // JSON 对象的键序不稳定（serde_json Map 是 BTreeMap），按字段断言而不是按字符串前缀
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["tool"], "get_me");
        assert_eq!(v["error"]["code"], "invalid_args");
        assert_eq!(v["error"]["message"], "参数不合法：x");
        assert_eq!(v["error"]["issues"][0], "缺少必填参数 y");
        assert!(!is_error(&ToolReply::Ok));
    }

    #[test]
    fn iso_and_token_estimate() {
        assert_eq!(unix_to_iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(unix_to_iso(1767225600), "2026-01-01T00:00:00.000Z");
        assert_eq!(estimate_tokens_cjk("你好world"), (2, 5));
        assert_eq!(estimate_tokens(2, 5), 4);
        assert_eq!(estimate_tokens(0, 0), 0);
        assert_eq!(estimate_tokens(100, 0), 100);
        assert_eq!(estimate_tokens(0, 100), 25);
    }
}
