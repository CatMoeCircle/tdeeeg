//! 系统集成（App 侧接线）：关闭请求 → 隐藏到托盘、窗口几何记忆、托盘 / 媒体控件初始化与退出清理。
//!
//! 平台差异都在 `crate::tray` / `crate::smtc` / `crate::window_state` 内部用 `#[cfg]` 处理，
//! 这里只做与 App 状态相关的决策。

use super::*;
use eframe::egui;

impl App {
    /// eframe 建窗后调用一次：应用身份、窗口几何记忆、系统托盘、SMTC。
    pub(super) fn init_system_integration(&mut self, ctx: &egui::Context) {
        // 应用身份必须早于 SMTC 会话创建：媒体面板在会话注册时按 AUMID 解析应用名 /
        // 图标，AUMID 与开始菜单快捷方式的约定见 crate::smtc。
        crate::smtc::prepare_identity();
        crate::window_state::init(ctx, self.hwnd);
        if crate::tray::install(ctx) {
            eprintln!("[tray] 系统托盘已安装");
        } else {
            eprintln!("[tray] 系统托盘不可用（关闭按钮保持普通退出）");
        }
        // 只有拿到 HWND 才能发布 SMTC 会话（非 Windows 平台 hwnd 恒为 None）。
        if let Some(hwnd) = self.hwnd {
            crate::smtc::init(hwnd);
        }
    }

    /// 每帧系统集成钩子：必须在 App::ui 的任何 early-return 之前调用。
    pub(super) fn system_integration_tick(&mut self, ctx: &egui::Context) {
        self.handle_main_close_request(ctx);
        crate::window_state::tick(ctx);
    }

    /// 关闭按钮：托盘可用时取消关闭并隐藏窗口（可从托盘菜单退出）；
    /// 托盘不可用（非 Windows / 安装失败 / 已从托盘选择退出）时放行普通关闭。
    fn handle_main_close_request(&mut self, ctx: &egui::Context) {
        if !ctx.input(|input| input.viewport().close_requested()) {
            return;
        }
        // 先落盘再隐藏：窗口隐藏后 winit 不再回传真实几何。
        crate::window_state::flush();
        let hide_to_tray = crate::tray::is_installed() && !crate::tray::quit_requested();
        if hide_to_tray {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            eprintln!("[tray] 关闭按钮 → 隐藏到托盘（托盘菜单「退出」才真正退出）");
        }
    }
}
