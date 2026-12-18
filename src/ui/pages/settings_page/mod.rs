//! 设置主页 + 外观/主题/壁纸页。
//!
//! 结构、分组、图标磁贴、卡片/行高、分段控件与选项卡都规格重排：
//! - 设置主页：资料卡 + 7 张分组卡（圆角 12、白 55% 底、组内不画分隔线），条目含 36px 彩色磁贴；
//! - 外观页：返回圆钮 + 18px 标题 + 分隔线 + A~F 区块（区块标题带右侧分隔线）。
//!
//! 二级页：外观 / 主题 / 对话壁纸在这里；其余设置页见 `settings_account` /
//! `settings_security` / `settings_net` 三个模块（共用 `settings_kit` 的页壳与行控件）。
//!
//! 本文件只是门面：实现按职责拆到同级子模块，re-export 保持
//! `crate::ui::pages::settings_page::X` 与 `X::foo()` 的原路径全部可用。

mod appearance;
mod common;
mod menu;
mod preview;
mod theme;
mod wallpaper;

// SettingsPage 枚举 + impl 已搬到共享数据层；通过 re-export 保持 crate::ui::pages::settings_page::SettingsPage 路径可用。
pub use crate::data::settings_page::SettingsPage;

/// 语言页动作：纯数据定义在 crate::data::language，这里 re-export 保持公开路径稳定。
pub use crate::data::language::LanguageAction;

pub use appearance::appearance_page;
pub use common::{PageOutcome, PreviewAccount, SettingsAction, SettingsCommand, WallpaperCommand};
pub use menu::{settings_menu, settings_profile_entry};
pub use theme::theme_page;
pub use wallpaper::wallpaper_page;

pub(crate) use common::{
    card, divider, hint, link_row, option_card, preview_card, section_end, section_header,
    segment_control, switch_row,
};
