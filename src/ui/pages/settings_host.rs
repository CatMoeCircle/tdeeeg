//! 设置主页宿主（左栏）：资料入口 → 音乐入口条 → 设置菜单，以及设置详情页的空态占位。
//!
//! 二级页本身仍由 `ui::settings_*` 页面函数绘制，App 只负责路由与 outcome 处理；
//! 本模块负责设置页宿主绘制（`add_space`、`placeholder`、音乐条）。
//! 音乐条位置：在「个人信息」资料入口之下、菜单列表之上。

use eframe::egui::Ui;

use crate::settings::Settings;
use crate::store::models::AvatarPhoto;
use crate::ui::components::icons::Icon;
use crate::ui::components::widgets;
use crate::ui::pages::music_player::{self, MusicEntryStyle, MusicPlayerEvent, MusicPlayerState};
use crate::ui::pages::settings_page::{self, SettingsAction, SettingsPage};

/// 宿主绘制数据。除音乐播放器（页面本地状态，绘制时会推进）外全部只读借用。
pub struct SettingsHostData<'a> {
    /// 当前账户资料 `(显示名, 简介, 渐变色下标)`。
    pub profile: &'a (String, String, u8),
    /// 自己的头像照片。
    pub self_photo: Option<&'a AvatarPhoto>,
    /// TDLib 版本号（菜单底部展示）。
    pub tdlib_version: &'a str,
    /// 当前二级页（菜单高亮）。
    pub current: SettingsPage,
    /// 音乐播放器；None = 还没建播放器。
    pub music: Option<&'a mut MusicPlayerState>,
}

/// 宿主动作：UI 只产出这两类，业务由 App 处理。
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsHostAction {
    /// 音乐入口事件（切歌 / 右键菜单 / 播放错误）。
    Music(MusicPlayerEvent),
    /// 设置菜单点击。
    Menu(SettingsAction),
}

/// 宿主 UI 本地状态。
///
/// 目前为空：设置主页的展开 / 滚动 / 高亮全部由 egui 自身的 memory 与
/// `SettingsHostData::current` 决定，没有任何跨帧的业务外状态。保留类型是为了
/// 满足组件契约（Data / Action / State 三件套），后续要加本地状态时直接加字段。
#[derive(Clone, Default)]
pub struct SettingsHostState {}

/// 设置主页左栏：资料入口 → 音乐入口条 → 设置菜单。
pub fn show_body(
    ui: &mut Ui,
    _state: &mut SettingsHostState,
    data: &mut SettingsHostData<'_>,
    settings: &mut Settings,
) -> Vec<SettingsHostAction> {
    let mut actions: Vec<SettingsHostAction> = Vec::new();
    // Android 竖屏无顶部栏：设置根页的背景已铺到屏幕顶边，正文起点先让出状态栏高度。
    let top_safe = crate::ui::top_safe_inset(ui.ctx());
    if top_safe > 0.0 {
        ui.add_space(top_safe);
    }

    // 个人资料入口：顶部的资料卡，音乐条必须在它下方。
    let profile_action = settings_page::settings_profile_entry(ui, data.profile, data.self_photo);
    if profile_action != SettingsAction::None {
        actions.push(SettingsHostAction::Menu(profile_action));
    }

    // 音乐入口挂在宿主里，覆盖层打开时只是被盖住（不是隐藏）。
    // 入口自己推进 Ui 光标并画卡片；`wants_animation` 的返回值在这里不消费，
    // 因此不额外请求重绘。
    if let Some(player) = data.music.as_deref_mut() {
        if player.current().is_some() {
            let events = music_player::show_entry(ui, player, MusicEntryStyle::Standalone);
            actions.extend(events.into_iter().map(SettingsHostAction::Music));
            // 入口与设置菜单之间的间隔。
            ui.add_space(4.0);
        }
    }

    match settings_page::settings_menu(ui, data.tdlib_version, data.current, settings) {
        SettingsAction::None => {}
        action => actions.push(SettingsHostAction::Menu(action)),
    }

    actions
}

/// 二级页宿主占位：Home 的空态由本宿主绘制。
///
/// 返回 true 表示本帧已经画完，App 不需要再路由到具体页面函数。
pub fn show_detail(ui: &mut Ui, page: SettingsPage) -> bool {
    if page != SettingsPage::Home {
        return false;
    }
    let title = crate::i18n::tr("Settings", "Settings");
    widgets::placeholder(
        ui,
        Icon::Settings,
        &title,
        "own.settings-misc.select_a_setting_on_the_left",
    );
    true
}
