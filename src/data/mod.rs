//! 框架无关的共享数据：图标、登录状态、分组标签、设置页路由与文本工具。

pub mod calendar;
pub mod chat_list;
pub mod emoji;
pub mod folder_icons;
pub mod icons;
pub mod language;
pub mod links;
pub mod login;
pub mod lucide_data;
pub mod maps;
pub mod poll_media;
pub mod profile_badges;
pub mod profile_rating;
pub mod qr;
pub mod settings_page;
pub mod text;
pub mod tgico_data;

pub use language::LanguageAction;
pub use qr::qr_svg;

/// Telegram 图标字体 tgico。
///
/// 资源不再编进二进制：每次调用都走 src/assets.rs 的进程内缓存（只读一次磁盘）。
pub fn font_tgico() -> &'static [u8] {
    crate::assets::bytes("assets/fonts/tgico.ttf")
}

/// 表情分类栏等私用区图标字形（E911、E920–E927 等），家族名 "Telegram"。
pub fn font_telegram() -> &'static [u8] {
    crate::assets::bytes("assets/fonts/telegram.ttf")
}

/// 全局 emoji 字体（assets/fonts/apple.ttf）：位图彩色字体（CBDT/CBLC），
/// name 表里的家族名是 "Segoe UI Emoji"，注册后由主题的字体回退链优先命中。
pub fn font_apple_emoji() -> &'static [u8] {
    crate::assets::bytes("assets/fonts/apple.ttf")
}
