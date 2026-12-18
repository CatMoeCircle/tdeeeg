//! 资料页（用户 / 频道 / 群组）：整页渲染在右侧内容区。
//!
//! - 第一部分 hero：返回圆钮 + 96pt 圆形头像 + 24pt 昵称 + 认证/诈骗徽标 + 状态行 + 64pt 操作按钮排；
//! - 第二部分用户音乐卡（仅用户模式，有资料音乐时）；
//! - 第三部分个人信息卡：简介 / 手机号 / 用户名 / 生日 / 位置 / ID（单卡片 + 行间分隔线）；
//! - 第四部分标签栏（SlidingTabBar，外观跟随设置里的分组样式 folder_style）；
//! - 第五部分标签内容（共享媒体宫格 / 文件 / 链接 / 音乐 / 语音 / 动态 / 礼物 / 成员），
//!   由 ui::pages::profile_content 绘制。
//!
//! 页面自己带纵向滚动；左栏（会话/联系人/设置）保持进入前的栏目，返回只清掉资料页。
//!
//! 本模块按职责拆成子模块（`mod.rs` 只留模块声明、共享尺寸常量与对外重导出）：
//! `state` 状态与动作类型 / `page` 整页骨架 / `hero` 头顶区 / `top_bar` 吸顶顶栏与标签栏 /
//! `menu` 更多菜单与共享右键菜单 / `cards` 各类卡片 / `info_card` 信息卡与机器人区块 /
//! `dialogs` 弹窗 / `paint` 主题色与绘制工具 / `tests` 单测。

mod bot_add;
mod cards;
mod dialogs;
mod hero;
mod info_card;
mod menu;
mod page;
mod paint;
mod report_chat;
mod state;
#[cfg(test)]
mod tests;
mod top_bar;

const HERO_TOP: f32 = 40.0; // pt-10
const AVATAR: f32 = 96.0; // w-24 h-24
const ACTION: f32 = 64.0; // w-16 h-16
/// 评级徽章在状态行里的边长。
const RATING_BADGE: f32 = 24.0;
/// 资料页顶部栏高度（与聊天页头胶囊一致）。
const PROFILE_BAR_H: f32 = 52.0;
/// 停靠后身份列（16pt 昵称行 + 4 + 状态行）的半高：停靠时整列中心对准栏中心。
/// 昵称在停靠时收到 16pt，这个常数就按那个高度算，不要再按 24pt 的 hero 尺寸估。
const IDENTITY_HALF_H: f32 = 20.0;
/// 滚动内容顶部留白：返回钮 / 停靠后的身份列不再贴死页顶。
const TOP_INSET: f32 = 8.0;
/// 顶部栏下沿的渐隐带高度：内容从「被页面底色盖住」平滑过渡到「完全可见」。
const TOP_FADE_TAIL: f32 = 26.0;

/// 标签栏容器上下内边距。
const TAB_BAR_PAD_Y: f32 = 8.0;
/// 选中态滑动时长。
const TAB_SLIDE: f64 = 0.30;

pub(crate) use bot_add::{BotAddStage, BotAddState, BotTargetChat};
pub(crate) use cards::wallet_overlay;
pub(crate) use menu::{close_shared_menu, is_open as shared_menu_open};
pub use menu::request_shared_menu;
pub use page::{profile_page, profile_page_with_state};
pub use report_chat::{ReportChatOption, ReportChatState};

pub use state::{
    ProfileCopyJsonKind, ProfileMenuItem, ProfileMenuRequest, ProfileOutcome, ProfileTabUiState,
    ProfileUiAction, ProfileUiState,
};
