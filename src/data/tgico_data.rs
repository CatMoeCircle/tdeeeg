// 由 scripts/gen-tgico.mjs s 生成，勿手改。
// tgico.ttf 码点表：name -> Unicode 码点。

/// 全部 tgico 图标（顺序 = CSS 出现顺序）。
#[allow(dead_code)]
pub const TGICO_ICONS: &[(&str, u32)] = &[
    ("avatar-deletedaccount", 0xe979),
    ("pin", 0xe9da),
    ("lock", 0xea2a),
    ("secret", 0xe9e2),
    ("premium-lock", 0xea31),
    ("favorite", 0xea47),
    ("favorite-filled", 0xea48),
    ("card", 0xe94c),
    ("shield", 0xe909),
    ("key", 0xe9ce),
    ("call", 0xea17),
    ("todo-done", 0xe958),
    ("todo-add", 0xe959),
    ("todo-undone", 0xe95b),
    ("comments", 0xe965),
    ("transcribe", 0xe935),
    ("summary-collapse", 0xe963),
    ("summary-expand", 0xe98f),
];

/// 按 CSS 类名（去掉 tgico- 前缀）查码点。
pub fn codepoint(name: &str) -> Option<u32> {
    match name {
        "avatar-deletedaccount" => Some(0xe979),
        "pin" => Some(0xe9da),
        "lock" => Some(0xea2a),
        "secret" => Some(0xe9e2),
        "premium-lock" => Some(0xea31),
        "favorite" => Some(0xea47),
        "favorite-filled" => Some(0xea48),
        "card" => Some(0xe94c),
        "shield" => Some(0xe909),
        "key" => Some(0xe9ce),
        "call" => Some(0xea17),
        "todo-done" => Some(0xe958),
        "todo-add" => Some(0xe959),
        "todo-undone" => Some(0xe95b),
        "comments" => Some(0xe965),
        "transcribe" => Some(0xe935),
        "summary-collapse" => Some(0xe963),
        "summary-expand" => Some(0xe98f),
        _ => None,
    }
}
