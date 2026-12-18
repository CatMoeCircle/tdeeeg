//! 业务层入口：每帧只读数据 + 动作式入口，返回 AiComposerRequest。

use super::config::AiInputConfig;
use super::state::AiInputState;
use super::types::{composer_requests, AiComposerRequest};
use eframe::egui::{self, Ui};

/// AI 输入框的每帧只读数据：输入配置 + 可选的上下文用量行。
pub struct AiComposerData {
    pub config: AiInputConfig,
    /// 输入框下方的上下文用量行（没有活动会话 / 正在跑时不画）。
    pub context: Option<crate::ui::components::ai_context_info::AiContextData>,
}

/// 动作式入口：只读 data + 输入框状态，画输入框（含引用预览）并按需画用量行，
/// 返回交给业务层的请求。组件不碰 App / TDLib。
/// 设置页的只读模板预览。
///
/// 与 [entry] 画的是同一个组件、同一套几何，只是 `config.preview = true`：
/// 交互全关、菜单不弹、拖放不接，透明度不变。状态挂在 egui 临时存储里
/// （设置页每次重绘都是同一个 Id，草稿 / 动画跨帧保留，退出设置页自动回收）。
pub fn preview(ui: &mut Ui, id: egui::Id, config: &AiInputConfig) {
    let mut state = ui
        .ctx()
        .data_mut(|data| data.get_temp_mut_or_default::<AiInputState>(id).clone());
    state.show(ui, config);
    ui.ctx().data_mut(|data| data.insert_temp(id, state));
}

pub fn entry(
    ui: &mut Ui,
    state: &mut AiInputState,
    data: &AiComposerData,
) -> Vec<AiComposerRequest> {
    let actions = state.show(ui, &data.config);
    let requests = composer_requests(actions);
    if let Some(context) = data.context.as_ref() {
        crate::ui::components::ai_context_info::show(ui, context, false);
    }
    requests
}
