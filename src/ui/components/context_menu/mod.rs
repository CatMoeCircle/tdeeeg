//! 通用 egui 右键/更多菜单。
//!
//! 点锚点优先向右下展开，
//! 控件锚点优先贴在下方并左对齐；空间不足时翻转，最终位置夹在视口内。面板从贴住
//! 锚点的角做一次短促的 spring 弹出，点击外部或 Esc 关闭，子菜单支持悬停/点击展开以及
//! 左右键回退。实现只使用 egui。
//!
//! 调用方每帧调用 ContextMenu::show，并在需要时取走动作：
//!
//! ```ignoreignore
//!     let mut menu = ContextMenu::new();
//!     if let Some(position) = crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &row) {
//!         menu.open_at(
//!             ui.ctx(),
//!             position,
//!             Menu::new()
//!                 .item(MenuItem::new("打开", move || open_chat()))
//!                 .separator()
//!                 .item(MenuItem::new("删除", move || delete_chat()).danger()),
//!         );
//!     }
//!     let _ = menu.show(ui.ctx());
//!     if let Some(action) = menu.take_action() {
//!         action(); // 执行前菜单已经关闭
//!     }
//! ```
//!
//! 模块按职责拆分，对外路径为 `crate::ui::components::context_menu`：
//! `model` 菜单项/分隔条/面板/锚点模型 / `paint` spring 弹出动画与面板行渲染 /
//! `host` 控制器、面板栈与键盘指针事件 / `placement` 定位、翻转与夹取。

use crate::theme;
use eframe::egui::{Color32, Order, Pos2};

mod host;
mod model;
mod paint;
mod placement;
pub mod reaction_bar;

pub use host::{ContextMenu, MenuResponse};
pub use model::{Menu, MenuAction, MenuAnchor, MenuAvatar, MenuItem, ReactionRow};

/// 菜单项行高（逻辑像素）。
const ROW_H: f32 = 32.0;
/// 菜单面板所在的层。宿主需要把菜单抬到别的 Foreground 浮层之上时按这个值构造 LayerId。
pub(super) const MENU_ORDER: Order = Order::Foreground;
/// 带头像的两行菜单项行高（发送身份列表：头像 + 名字 + 副标题）。
const ROW_H_TWO_LINE: f32 = 60.0;
/// 菜单项头像直径（身份列表 w-9 ≈ 36–38pt）。
const AVATAR_SIZE: f32 = 38.0;
/// 有头像时文字列的左边距（头像左内缩 8 + 直径 + 间距 12）。
const AVATAR_LABEL_LEFT: f32 = 8.0 + AVATAR_SIZE + 14.0;
/// 面板顶部标题行高。
const HEADER_H: f32 = 30.0;
/// 两行折行标题（链接目标地址等）的行高。
const HEADER_WRAPPED_H: f32 = 42.0;
/// 分隔条高度（含上下留白）。
const SEP_H: f32 = 9.0;
/// 面板内边距。
const PAD: f32 = 5.0;

fn pos2(x: f32, y: f32) -> Pos2 {
    Pos2::new(x, y)
}

pub(super) fn hover_fill() -> Color32 {
    theme::blend(
        theme::card_bg(),
        theme::text_primary(),
        if theme::is_dark() { 0.11 } else { 0.065 },
    )
}

pub(super) fn danger_hover_fill() -> Color32 {
    theme::blend(
        theme::card_bg(),
        theme::error(),
        if theme::is_dark() { 0.14 } else { 0.085 },
    )
}
