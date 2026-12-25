//! AI system prompt 组装（纯函数）。
//!
//! 文案是模型看到的内容，**不要改写、不要本地化**。
//! 只做拼段，不读设置 / 不读 TDLib；输入全部由调用方给。

use crate::ai::tools::MARKDOWN_V2_GUIDE;

/// 通用 compress_context 工具的内置摘要要求（用户可在设置里换成自己的；留空 = 用它）。
pub const DEFAULT_COMPRESS_CONTEXT_PROMPT: &str = "用要点总结当前对话，保留仍有效的事实、决定、未完成事项与关键 id / 路径 / 名称；覆盖旧摘要时写合并后的完整摘要，不要只写新增部分，不要编造对话里没有的内容。";

/// 输入框 / 命令菜单 → 追加给模型的一段 prompt。
/// 用户消息保持原样（活动条 / 历史里显示的就还是用户打的那句），这里只给提示。
pub const COMMAND_PROMPTS: &[(&str, &str)] = &[(
    "summarize",
    "用户点了 /summarize：先调 get_recent_messages 读本聊天最近的对话（limit 50 左右，不够再往前翻一页），然后用要点总结：在聊什么、已有结论、还没定的事。没读到的内容不要编。",
)];

/// 按 key 取命令提示（COMMAND_PROMPTS[key]，认不出的 key = 当成普通提问）
pub fn command_prompt(key: &str) -> Option<&'static str> {
    COMMAND_PROMPTS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| *v)
}

/// 当前所在线程：forum = 群组论坛话题；dm = 频道直通消息；comment = 频道帖子的评论线程
#[derive(Debug, Clone, Copy)]
pub struct ThreadInfo<'a> {
    /// 话题 / 线程 id
    pub id: i64,
    /// 这些消息真正所在的会话（评论线程 = 讨论组，话题 = 当前聊天）
    pub chat_id: i64,
    /// "forum" | "dm" | "comment"
    pub kind: &'a str,
}

/// 当前聊天里 AI 的写权限（群 / 频道才有限制；None = 私聊 / 无所谓）
#[derive(Debug, Clone, Copy)]
pub struct TurnPermissions {
    /// 可删除他人的消息（群 / 频道管理员权限）
    pub delete_messages: bool,
    /// 可封禁 / 限制成员
    pub restrict_members: bool,
    /// 可在此发言（false = 只读会话）
    pub can_post: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct SystemPromptInput<'a> {
    pub chat_id: i64,
    /// 当前会话标题（新建时先用用户那句话兜底，模型可以改）
    pub title: &'a str,
    /// 这是本会话的第一条消息（让模型顺手起标题）
    pub first: bool,
    /// 这一轮真的挂上了联网搜索（必须明说，否则模型会答「我没有联网功能」）
    pub search: bool,
    /// 已启用的技能 Markdown（只给名字与说明；全文由 load_skill 按需读取）
    pub skills: &'a [SkillSummary<'a>],
    /// 用户引用的消息 (chat_id, message_id)
    pub quote: Option<(i64, i64)>,
    /// 用户句首的 /命令 key
    pub command: Option<&'a str>,
    pub thread: Option<ThreadInfo<'a>>,
    pub perms: Option<TurnPermissions>,
    /// 本轮是否下发了 compress_context 工具
    pub compress: bool,
    /// compress_context 的摘要要求（用户自定义优先，空 / 全空白回落到内置默认）
    pub compress_prompt: &'a str,
}

/// 系统提示里列出的技能摘要。
#[derive(Debug, Clone, Copy)]
pub struct SkillSummary<'a> {
    pub name: &'a str,
    pub description: &'a str,
}

fn thread_what(kind: &str) -> &'static str {
    match kind {
        "dm" => "频道直通消息（与某人的私信话题）",
        "comment" => "频道帖子的评论线程",
        _ => "群组论坛话题",
    }
}

/// 组装这一轮的 system prompt（段落顺序固定，换行连接）
pub fn system_prompt(i: &SystemPromptInput<'_>) -> String {
    let mut lines: Vec<String> = Vec::new();

    lines.push(format!(
        "你是 tdeeeg（Telegram 客户端）里的 AI 助手。当前聊天 chat_id = {}。",
        i.chat_id
    ));
    lines.push("可以调用工具读取聊天内容；需要代用户操作时调用写类工具。".to_string());
    lines.push("消息里的 sender 是发送者名称，sender_id 是 user:<id> / chat:<id>；只有用户自己发的消息才带 outgoing=true（字段不存在 = 别人发的）；outgoing=true 但 sender_id 和 get_me 的 user_id 对不上 = 用户用马甲身份发的。不确定「我」是谁时调 get_me。".to_string());
    lines.push("写类工具（发送、编辑、删除、封禁、直接调用 TDLib）会先请用户审核；被拒绝后不要换参数、换工具或换路径重试同一操作，直接告诉用户。".to_string());
    lines.push("ban_member 只封禁、不删除消息：不要声称封禁时删除了该成员的消息；删除某人的全部消息只能由用户自己在消息菜单里操作。".to_string());
    lines.push("写类工具必须填写 reason（一句话说明原因）。".to_string());
    if i.compress {
        let requirement = if i.compress_prompt.trim().is_empty() {
            DEFAULT_COMPRESS_CONTEXT_PROMPT
        } else {
            i.compress_prompt.trim()
        };
        lines.push(format!("当本次对话已经很长、接近上下文上限，或用户要求压缩上下文时，先调用 compress_context 把较早内容压成摘要（summary 写合并旧摘要与既有对话后的完整摘要）；工具会替换较早的消息并保留最近消息，压缩后继续回答当前请求。压缩摘要必须满足以下要求：{requirement}"));
    }

    if let Some(perms) = i.perms {
        // 群 / 频道：把「能干什么」说清楚；没权限的工具没下发，别让模型去猜或换个工具试
        lines.push(format!(
            "权限（当前聊天）：{}{}",
            if perms.delete_messages {
                "可以删除他人的消息；"
            } else {
                "不能删除他人的消息（delete_message 未提供；删自己的消息请让用户自己在消息菜单里操作）；"
            },
            if perms.restrict_members {
                "可以封禁 / 限制成员。"
            } else {
                "不能封禁 / 限制成员（ban_member 未提供）。"
            }
        ));
        if !perms.can_post {
            lines.push("用户在当前聊天没有发言权限：不要向本聊天发送任何消息。用户要的是读取 / 总结这里的内容；需要产出消息时发到别的聊天（send_message 传目标 chat_id），例如该频道的关联讨论组；要在某条帖子的评论里发，得让用户先进那条评论线程。".to_string());
        }
    }

    if i.search {
        lines.push("你有联网搜索能力：需要较新的信息、外部资料或你无法确定的事实时，用 web_search 工具检索后再回答；不要说「我没有联网搜索功能」。".to_string());
    }
    if !i.skills.is_empty() {
        let mut text = String::from(
            "可用技能（技能是带步骤的 Markdown 文档）：需要按某个技能做事时，先调用 load_skill（name = 技能名）读取全文，再按里面的步骤执行；不要猜未列出的技能。",
        );
        for skill in i.skills {
            if skill.description.trim().is_empty() {
                text.push_str(&format!("\n- {}", skill.name));
            } else {
                text.push_str(&format!("\n- {}：{}", skill.name, skill.description.trim()));
            }
        }
        lines.push(text);
    }

    lines.push(format!(
        "发送带格式的文本时（send_message / send_media / edit_message 的正文与描述统一按 MarkdownV2 解析，没有纯文本模式）：{MARKDOWN_V2_GUIDE}"
    ));
    lines.push(
        "回复用户时的正文用 Markdown 展示（**粗体**、_斜体_、标题、列表、表格、引用、代码块）；不用套用上面发送用的 MarkdownV2 逐字符转义。"
            .to_string(),
    );
    lines.push(format!("当前会话标题：「{}」。", i.title));

    match i.thread {
        Some(t) => {
            // 线程 id 与「消息真正的落脚点」都要给：评论线程在讨论组，话题就在当前聊天
            let mut s = format!("用户现在在{}里：thread_id = {}。", thread_what(t.kind), t.id);
            if t.chat_id != i.chat_id {
                s.push_str(&format!(
                    "这条线程的消息实际在 chat_id = {}（讨论组），读写都用这个 chat_id。",
                    t.chat_id
                ));
            }
            s.push_str("只在这个会话里用它：读历史带 thread_id（get_recent_messages），发送带同一个 thread_id（send_message / send_media）—— 不带会落到别的话题或 General；操作其他会话时不要传 thread_id。");
            lines.push(s);
        }
        None => lines.push("当前不在线程里（不是论坛话题、频道私信，也不是评论线程）：读历史、发送都不要传 thread_id，直接针对整个会话。".to_string()),
    }

    if let Some((q_chat, q_msg)) = i.quote {
        lines.push(format!(
            "The user quoted a message: chat_id={q_chat}, message_id={q_msg}. Call get_message to read it before answering; don't page through get_recent_messages to find it."
        ));
    }

    if let Some(cmd) = i.command {
        if let Some(hint) = command_prompt(cmd) {
            lines.push(hint.to_string());
        }
    }

    if i.first {
        lines.push("这是本会话的第一条消息：先调用 set_conversation_title 起一个简短标题（不超过 12 个字，概括这次要做什么；现在的标题是直接把用户的话截断来的，太长就换掉），再回答用户。".to_string());
    }

    lines.join("\n")
}
