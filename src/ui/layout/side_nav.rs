//! 宽屏侧边导航组件：账号头像 / 顶部栏目 / 底部下载与设置。
//!
//! 手机单栏的导航在 `bottom_nav.rs`（底部悬浮胶囊 + 整页左右滑动）。
//!
//! 只输出 [\`SideNavAction\`]；路由切换、资料页关闭、下载面板开关都由
//! \`src/app/ui_shell.rs\` 分发。

use eframe::egui::{self, Color32, Pos2, Rect, Ui};

use crate::store::models::AvatarPhoto;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;

const BTN: f32 = 40.0;

/// 导航栏目（UI 侧镜像，业务层的 \`Route\` 由 App 映射）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavRoute {
    Chats,
    Contacts,
    Archived,
    Settings,
    Profile,
}

/// 渲染侧边导航所需的只读快照。
pub struct SideNavData<'a> {
    /// 导航栏底色（App 从当前 Theme 实例取，避免组件依赖 App 主题状态）。
    pub sidebar_bg: Color32,
    /// 头像显示在窗口标题栏时，导航栏顶部不画头像。
    pub avatar_in_titlebar: bool,
    /// 当前用户昵称。
    pub profile_name: &'a str,
    /// 头像渐变配色下标。
    pub profile_accent: u8,
    /// 自己的头像照片。
    pub profile_photo: Option<&'a AvatarPhoto>,
    /// 归档入口是否放在侧边导航（设置里的「归档位置」）。
    pub archive_in_sidebar: bool,
    /// 当前路由。
    pub route: NavRoute,
    /// 下载管理器是否展开（下载按钮选中态）。
    pub downloads_open: bool,
}

/// 侧边导航产生的动作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SideNavAction {
    /// 切换路由。
    Navigate(NavRoute),
    /// 切换下载管理器。
    ToggleDownloads,
    /// 点了账号头像：打开账户菜单。
    OpenAccountMenu,
}

/// 侧边导航没有需要跨帧保留的 UI 局部状态。
#[derive(Default)]
pub struct SideNavUi;

pub fn show(ui: &mut Ui, _state: &mut SideNavUi, data: &SideNavData<'_>) -> Vec<SideNavAction> {
    let mut actions = Vec::new();

    egui::Panel::left("side_nav")
        .resizable(false)
        .exact_size(56.0)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(data.sidebar_bg))
        .show(ui, |ui| {
            let rect = ui.available_rect_before_wrap();
            let center_x = rect.center().x;

            // 顶部账号头像（默认上 4 + 头像 40 + 下 20；
            // titlebar 模式下头像移到窗口标题栏，顶部只留 12）
            let mut y = rect.top() + if data.avatar_in_titlebar { 12.0 } else { 4.0 };
            if !data.avatar_in_titlebar {
                let avatar = Rect::from_center_size(
                    Pos2::new(center_x, y + BTN * 0.5),
                    egui::vec2(BTN, BTN),
                );
                let avatar_resp = ui.interact(
                    avatar,
                    ui.scope_id().with("profile_avatar"),
                    egui::Sense::click(),
                );
                avatars::paint(
                    ui,
                    avatar,
                    data.profile_name,
                    data.profile_accent,
                    data.profile_photo,
                    100,
                    false,
                    Priority::High,
                );
                // 点侧栏头像打开账户菜单（个人资料入口在菜单头部的用户信息行）
                if avatar_resp.clicked() || avatar_resp.secondary_clicked() {
                    actions.push(SideNavAction::OpenAccountMenu);
                }
                y += BTN + 20.0;
            }

            // 上部导航：对话 / 联系人 / 归档
            let mut top_items = vec![
                (Icon::Chat, NavRoute::Chats),
                (Icon::Contacts, NavRoute::Contacts),
            ];
            // 归档入口位置：sidebar 时才出现在侧边导航栏
            if data.archive_in_sidebar {
                top_items.push((Icon::Archive, NavRoute::Archived));
            }
            for (icon, route) in top_items {
                let btn_rect = Rect::from_center_size(
                    Pos2::new(center_x, y + BTN * 0.5),
                    egui::vec2(BTN, BTN),
                );
                if nav_button(ui, btn_rect, icon, route == data.route) {
                    actions.push(SideNavAction::Navigate(route));
                }
                y += BTN + 8.0;
            }

            // 下部：下载 / 设置
            let settings_rect = Rect::from_center_size(
                // py-4 → 底内边距 16
                Pos2::new(center_x, rect.bottom() - 16.0 - BTN * 0.5),
                egui::vec2(BTN, BTN),
            );
            let download_rect = settings_rect.translate(egui::vec2(0.0, -BTN - 16.0));

            if nav_button(ui, download_rect, Icon::Download, data.downloads_open) {
                actions.push(SideNavAction::ToggleDownloads);
            }
            if nav_button(
                ui,
                settings_rect,
                Icon::Settings,
                data.route == NavRoute::Settings,
            ) {
                actions.push(SideNavAction::Navigate(NavRoute::Settings));
            }
        });

    actions
}

fn nav_button(ui: &mut Ui, rect: Rect, icon: Icon, active: bool) -> bool {
    let id = ui.scope_id().with(("nav_btn", icon as u8));
    let resp = ui.interact(rect, id, egui::Sense::click());

    // 选中/悬停都是白 40% 圆角底，图标保持灰色；选中态带 shadow-sm
    if active {
        widgets::hover_shadow(ui, rect, 8.0);
        ui.painter()
            .rect_filled(rect, 8.0, theme::glass_surface_active());
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::glass_surface());
    }

    let tint = if active {
        theme::text_primary()
    } else {
        theme::text_muted()
    };
    icons::paint(ui, icon, rect.shrink(10.0), tint);
    resp.clicked()
}
