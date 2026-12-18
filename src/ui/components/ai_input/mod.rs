//! AI 输入框的 egui 实现：
//!
//! - 玻璃输入卡、引用/附件芯片、多行草稿（最多五行）；
//! - + 附件、@ 来源、/ 命令、供应商/模型选择；
//! - 思考档位滑杆、拉满点阵粒子、发送/取消形变；
//! - 上/下/Tab/Enter/Escape 键盘操作。
//!
//! 组件只维护自己的瞬时状态，通过返回的 AiInputAction 与业务层通信，
//! 不读写 Settings、ChatStore。
//!
//! 模块按职责拆分，对外路径为 `crate::ui::components::ai_input`：
//! `config` 每帧输入配置 / `types` 公开数据类型与设置映射 / `state` 状态机 /
//! `menu` 浮层菜单（来源、命令、模型）/ `slider` 思考等级滑条面板 /
//! `paint` 绘制原语与输入卡渲染 / `composer` 业务层入口 / `tests` 单测。

mod composer;
mod config;
mod menu;
mod paint;
mod slider;
mod state;
mod types;

#[cfg(test)]
mod tests;

pub use composer::{entry, preview, AiComposerData};
pub use config::AiInputConfig;
pub use state::AiInputState;
pub use types::{
    ai_mode_active, composer_config, composer_requests, groups_from_settings, set_ai_mode,
    AiComposerRequest, AiInputAction, AiInputMenu, AiInputRow, AiInputRowIcon, PromptGroup,
    PromptModel, PromptSend,
};

/// 输入卡默认圆角：AiPromptBar 的 `--pb-radius: var(--app-radius-xl)`
/// 圆角风格 soft 下 xl = 18px（RADIUS_PRESETS.soft = [4, 6, 10, 14, 18]）。
const CARD_RADIUS: f32 = 18.0;
const CARD_PAD_X: f32 = 12.0;
const CARD_PAD_TOP: f32 = 12.0;
const CARD_PAD_BOTTOM: f32 = 8.0;
const SECTION_GAP: f32 = 8.0;
const MIN_TEXT_H: f32 = 36.0;
const MAX_TEXT_H: f32 = 160.0;
/// AI 输入卡外层的上下留白（AiInputArea 的 px-3 py-2.5：左右 12 / 上下 10）。
const COMPOSER_OUTER_V: f32 = 20.0;
/// 首帧还没实际到卡片高度时，给业务层预留的滚动区高度（约等于最小卡片 + 外层留白）。
const DEFAULT_COMPOSER_HEIGHT: f32 = 150.0;
/// 工具条按钮边长：`h-7 w-7`（ICON_BTN）/ `h-7`（TOOL_BTN）= 28px。
const TOOL_H: f32 = 28.0;
/// 发送键直径：`w-7 h-7` = 28px（rounded-full 圆形）。
const SEND_SIZE: f32 = 28.0;
/// 发送 / 停止图标尺寸：`<svg class="block w-4 h-4" viewBox="0 0 24 24">` = 16px。
const SEND_ICON: f32 = 16.0;
/// 图标描边宽度（SVG 用户单位）：svg 上写着 `stroke-width="2"`。
/// 换算成 pt 是 `2 * SEND_ICON / 24`，与 fill 一起构成 图标的实际粗细。
const SEND_ICON_STROKE: f32 = 2.0;

const ROW_H: f32 = 36.0;
const HEADER_H: f32 = 34.0;
const MENU_PAD: f32 = 4.0;
const MENU_GAP: f32 = 8.0;
const MENU_MAX_H: f32 = 288.0;
const MODEL_MENU_W: f32 = 280.0;
const EFFORT_MENU_W: f32 = 248.0;
const EFFORT_MENU_H: f32 = 102.0;
const SLIDER_W: f32 = 220.0;
const SLIDER_H: f32 = 22.0;
const SLIDER_EDGE: f32 = 11.0;

pub(super) fn ease_out_quint(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(5)
}

pub(super) fn ease_in_out_quint(t: f32) -> f32 {
    if t < 0.5 {
        16.0 * t.powi(5)
    } else {
        1.0 - (-2.0 * t + 2.0).powi(5) / 2.0
    }
}
