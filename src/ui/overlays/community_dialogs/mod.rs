//! 社区弹窗集合：社区详情弹窗 + 社区设置弹窗（
//!
//! 契约（与 app/community 侧对接）：
//! - 数据进、动作出：本模块只画界面，不发 TDLib 请求、不读 store 缓存；
//!   open 由调用方维护，本模块不会自己改 open（关闭只返回 Close 动作）。
//! - 调用方用 egui::Area(Order::Foreground, fixed_pos(0,0)) 包一层铺满窗口，
//!   本模块直接用 Context::viewport_rect() 画遮罩、把面板居中；
//!   遮罩点击命中检测在面板矩形内会被忽略，所以点面板空白不会误关。
//! - 面板高度要等布局完才知道，这里用「上一帧面板高度」做垂直居中（首帧用估算值），
//! 一帧内自动校正，保持一致。
//!
//! 几何依据（用 px，这里 1px = 1pt，Tailwind 默认值）：
//! - 壳：遮罩 fixed inset-0 bg-black/40；面板 w-105 = 420、max-h-[90vh]、rounded-2xl(16)、
//!   border black/10 或 white/10、bg-gray-100 / dark:bg-gray-900、shadow-2xl；
//! - 详情头：px-5(20) pt-4(16) pb-3(12)，社区头像 40、名称 text-lg(18/28) semibold、
//!   设置/关闭圆钮 32（图标 18 / 20）；
//! - 分段行：px-3(12) py-2.5(10)、头像 40、标题 text-sm(14/20) semibold、
//!   时间 text-xs(12/16)、预览 12 灰、类型徽标 rounded(4) px-1.5 py-0.5 text-[11px]；
//! - 分段标题：px-1 pt-2 pb-1.5 text-xs(12)；分段卡 rounded-xl(12) bg-white / gray-800；
//! - 设置页：96 头像、卡 rounded-xl、卡内 px-4 py-3、输入框 36 高 rounded-lg(8)、
//!   删除确认 320 宽 rounded-2xl p-5。
//!
//! 已知降级：
//! - backdrop-blur-sm 遮罩：egui 没有对话框后处理模糊，和 kit::modal_dialog 一样只压暗；
//! - 字体没有 bold 字重：semibold 用「0.4pt 偏移重绘」模拟（同 ui::pages::profile_content）；
//! - 图标缺 Camera / ShieldCheck / Inbox / UserMinus / Settings2，用近似 Lucide 图标兜底，
//!   详见各调用点注释。
//!
//! 模块按职责拆分，对外路径为 `crate::ui::overlays::community_dialogs`：
//! `types` 契约数据与动作 / `common` 弹窗外壳与外观 / `widgets` 共用行与骨架部件 /
//! `detail` 详情弹窗 / `settings` 设置弹窗 / `confirm` 删除确认 / `demo` 示例数据钩子。

mod common;
mod confirm;
mod detail;
mod settings;
mod types;
mod widgets;

#[cfg(feature = "demo")]
pub mod demo;

pub use detail::detail_dialog;
pub use settings::settings_dialog;
pub use types::{
    CommunityChatRowData, CommunityDetailAction, CommunityDetailData, CommunityDetailState,
    CommunitySettingsAction, CommunitySettingsData, CommunitySettingsState,
};

#[cfg(feature = "demo")]
pub use demo::demo_ui;
