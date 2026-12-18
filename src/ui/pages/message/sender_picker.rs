//! 输入区左侧的「发送身份」选择器。
//!
//! 群组里可以「以频道身份」「以个人账号身份」发言：TDLib 每个会话给出
//! chat.message_sender_id（当前选中）与 getChatAvailableMessageSenders（可选项）。
//! 可选项多于 1 个时，输入胶囊左侧画一个当前身份的小头像按钮；点开是向上飞出的身份列表，
//! 选中后由 App 发 setChatMessageSender，服务端再回 updateChatMessageSender。
//!
//! 列表复用项目通用的 ContextMenu（与顶栏「更多」/ 右键菜单同一套宿主）：
//! 输入胶囊所在的底部 Ui 只有输入条那么高，自己画 Area 会在点击命中上跟外层裁剪打架，
//! 通用菜单宿主已经在全站验证过，直接复用它的事件与关闭行为。

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui::{self, Rect, Sense, Ui, Vec2};

use crate::store::models::{AvatarPhoto, MessageSenderId};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::context_menu::{ContextMenu, Menu, MenuAnchor, MenuItem};
use crate::ui::components::icons::{self, Icon};

/// 头像按钮直径 40。
pub const BUTTON: f32 = 40.0;
/// 按钮与输入框之间的间距。
pub const BUTTON_GAP: f32 = 8.0;

/// 身份选择器的本地 UI 状态（是否展开；App 每帧借用）。
#[derive(Debug, Clone, Copy, Default)]
pub struct SenderPickerState {
    pub open: bool,
}

/// 一个可选身份的绘制数据（只读快照）。
#[derive(Debug, Clone)]
pub struct SenderEntry {
    pub sender: MessageSenderId,
    /// 显示名（频道标题 / 用户昵称）。
    pub name: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    /// 第二行说明：个人账号 / 「14,816 位订阅者」。
    pub subtitle: String,
    /// 需要 Telegram Premium 才能使用。
    pub needs_premium: bool,
}

/// 一帧的选择器数据。
pub struct SenderPickerData<'a> {
    /// 当前选中的身份；None = 会话不支持切换发送身份（整块不画）。
    pub current: Option<MessageSenderId>,
    pub entries: &'a [SenderEntry],
}

/// 选择器产生的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SenderPickerAction {
    #[default]
    None,
    /// 请求切换发送身份（App 发 setChatMessageSender）。
    Select(MessageSenderId),
    /// 点了需要 Premium 的身份：只提示订阅，不发请求。
    PremiumRequired,
}

/// 是否应该显示选择器：能切换身份，且可选身份多于一个。
pub fn visible(current: Option<MessageSenderId>, entries: &[SenderEntry]) -> bool {
    current.is_some() && entries.len() > 1
}

/// 画当前身份按钮；返回 (是否展开, 按钮矩形)。
///
/// center_y 是输入胶囊的竖向中线，left 是胶囊左内边距。
pub fn button(
    ui: &mut Ui,
    state: &mut SenderPickerState,
    data: &SenderPickerData<'_>,
    left: f32,
    center_y: f32,
) -> (bool, Rect) {
    let rect = Rect::from_center_size(
        egui::pos2(left + BUTTON * 0.5, center_y),
        Vec2::splat(BUTTON),
    );
    let response = ui.interact(rect, ui.scope_id().with("composer_sender"), Sense::click());
    if response.hovered() {
        ui.painter()
            .circle_filled(rect.center(), rect.width() * 0.5, theme::hover_bg());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let current = data
        .current
        .and_then(|sender| entry_for(data.entries, sender))
        .or_else(|| data.entries.first());
    match current {
        Some(entry) => {
            avatars::paint(
                ui,
                rect.shrink(2.0),
                &entry.name,
                entry.accent,
                entry.photo.as_ref(),
                100,
                false,
                Priority::Normal,
            );
        }
        None => {
            // 数据还没到：先画一个人形占位，避免按钮一闪一闪地换尺寸。
            icons::paint(ui, Icon::User, rect.shrink(10.0), theme::text_muted());
        }
    }
    if response.clicked() {
        state.open = !state.open;
    }
    (state.open, rect)
}

/// 菜单宿主：ContextMenu 含 FnOnce 闭包，不满足 egui 临时数据要求的
/// Clone + Send + Sync，与顶栏「更多」/ 右键菜单一致用 thread_local 持有。
struct PickerHost {
    menu: ContextMenu,
    slot: Rc<RefCell<Option<SenderPickerAction>>>,
}

thread_local! {
    static HOST: RefCell<Option<PickerHost>> = const { RefCell::new(None) };
}

/// 画身份列表面板（向上展开在按钮上方）。
///
/// 返回 (动作, 面板是否仍展开)；面板没打开时返回 (None, false)。
pub fn panel(
    ui: &mut Ui,
    state: &mut SenderPickerState,
    data: &SenderPickerData<'_>,
    anchor: Rect,
) -> (SenderPickerAction, bool) {
    let ctx = ui.ctx().clone();
    if !state.open || data.entries.is_empty() {
        close();
        return (SenderPickerAction::None, false);
    }
    let already_open = is_open();
    if !already_open {
        open_picker(&ctx, data, anchor);
    }
    let action: Option<SenderPickerAction> = HOST.with(|host| {
        let mut slot = host.borrow_mut();
        let Some(host) = slot.as_mut() else {
            return None;
        };
        let _ = host.menu.show(&ctx);
        if let Some(run) = host.menu.take_action() {
            run();
        }
        let action = host.slot.borrow_mut().take();
        if !host.menu.is_open() {
            *slot = None;
        }
        action
    });
    if let Some(action) = action {
        state.open = false;
        return (action, false);
    }
    // 菜单被点外部 / Esc 关掉：把展开态同步回来。
    let still_open = is_open();
    if !still_open {
        state.open = false;
    }
    (SenderPickerAction::None, still_open)
}

/// 收起身份列表（离开会话 / 切会话时调用）。
pub fn close() {
    HOST.with(|host| *host.borrow_mut() = None);
}

/// 身份列表是否展开。
pub fn is_open() -> bool {
    HOST.with(|host| host.borrow().is_some())
}

/// 按当前身份列表建菜单并打开。
fn open_picker(ctx: &egui::Context, data: &SenderPickerData<'_>, anchor: Rect) {
    let slot: Rc<RefCell<Option<SenderPickerAction>>> = Rc::new(RefCell::new(None));
    // 面板顶部一行说明 + 两行式身份行（名字 / 订阅数）。
    let mut menu = Menu::new()
        .width(260.0)
        .max_height(400.0)
        .header(crate::i18n::tr("SendMessageAsTitle", "以哪个身份发送消息…"));
    for entry in data.entries {
        let action = if entry.needs_premium {
            SenderPickerAction::PremiumRequired
        } else {
            SenderPickerAction::Select(entry.sender)
        };
        let slot = Rc::clone(&slot);
        let mut item = MenuItem::new(entry.name.clone(), move || {
            *slot.borrow_mut() = Some(action);
        })
        .subtitle(entry.subtitle.clone())
        .checked(data.current == Some(entry.sender));
        if entry.needs_premium {
            // Premium 身份左侧画锁：菜单的槽位优先级是 对勾 > 头像 > 图标，
            // 所以这里不设头像，让锁露出来——「这个身份不可选」比「它是谁」更要紧。
            item = item.icon(Icon::Lock);
        } else {
            // 普通身份用真实头像（照片没下好时 avatars::paint 先画渐变 + 首字母）。
            item = item.avatar(entry.name.clone(), entry.accent, entry.photo.clone());
        }
        menu = menu.item(item);
    }
    let mut context_menu = ContextMenu::with_id(egui::Id::unique("tdeeeg-composer-sender-picker"));
    // 用控件锚点（不是 Point）：菜单自己按实际面板高度决定贴按钮上方还是下方、
    // 左边对齐还是右翻。输入胶囊在窗口底部，所以实际总是向上展开、左缘与按钮对齐。
    context_menu.open(ctx, menu, MenuAnchor::element(anchor));
    HOST.with(|host| {
        *host.borrow_mut() = Some(PickerHost {
            menu: context_menu,
            slot,
        });
    });
}

/// 按 id 找条目。
pub fn entry_for(entries: &[SenderEntry], sender: MessageSenderId) -> Option<&SenderEntry> {
    entries.iter().find(|entry| entry.sender == sender)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: i64, premium: bool) -> SenderEntry {
        SenderEntry {
            sender: MessageSenderId::Chat(id),
            name: format!("频道 {id}"),
            accent: id as u8,
            photo: None,
            subtitle: "9 位订阅者".to_string(),
            needs_premium: premium,
        }
    }

    #[test]
    fn selector_is_visible_only_with_multiple_senders() {
        let one = [entry(1, false)];
        let two = [entry(1, false), entry(2, false)];
        assert!(!visible(None, &two), "会话不支持切换身份时不画");
        assert!(
            !visible(Some(MessageSenderId::User(7)), &one),
            "只有一个身份不画"
        );
        assert!(visible(Some(MessageSenderId::User(7)), &two));
    }

    #[test]
    fn entry_lookup_matches_sender_identity() {
        let entries = [entry(1, false), entry(2, true)];
        assert!(entry_for(&entries, MessageSenderId::Chat(2)).is_some_and(|e| e.needs_premium));
        assert!(entry_for(&entries, MessageSenderId::Chat(9)).is_none());
        assert!(entry_for(&entries, MessageSenderId::User(1)).is_none());
    }
}
