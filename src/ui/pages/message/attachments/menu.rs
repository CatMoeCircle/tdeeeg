//! 曲别针附件菜单。
//!
//! 面板直接复用全站通用菜单宿主 crate::ui::components::context_menu：与对话列表 / 消息
//! 右键菜单、顶栏「更多」、发送身份列表是同一套外观与交互——card_bg 面板 + divider 描边 +
//! glass_shadow 阴影 + 圆角 10、行高 32、hover 用 theme::list_hover() 按行圆角填充、spring
//! 弹出动画、点击外部 / Esc 关闭、上下键 / Home / End 选择、Enter 激活。
//!
//! 七项顺序保持一致（图片和视频 / 文件 / 音乐 / 清单 / 投票 / 名片 / 位置）。
//! 行右侧槽位：清单需要 Telegram Premium 而当前不是 Premium 时画 premium 锁
//! （MenuItem::trailing_lock），点击只返回 AttachMenuAction::PremiumRequired，不发请求——
//! 提示由调用方 toast（V3）。
//!
//! 交互契约：
//! - button 就地翻转 state.open 并返回「本帧结束时的展开态」，调用方与上一帧投影比较得出点击；
//! - panel 选中任一项后返回 Some(action) 并把 state.open 置 false；
//! - 面板被点外部 / Esc 关掉时 state.open 同步为 false，调用方据此把 App 的展开态归零；
//! - 展开态的唯一持久持有者是 App 的 ComposerState，这里只持有菜单宿主本身。

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui::{self, Rect, Sense, Ui, Vec2};

use crate::i18n;
use crate::store::permissions::AttachRights;
use crate::theme;
use crate::ui::components::context_menu::{ContextMenu, Menu, MenuAnchor, MenuItem};
use crate::ui::components::icons::{self, Icon};

/// 曲别针按钮直径。
pub const BUTTON: f32 = 40.0;
/// 曲别针图标边长。
const BUTTON_ICON: f32 = 20.0;
/// 面板首选宽度：右键菜单默认 220，这里收窄到 200（七项文案都很短）。
const WIDTH: f32 = 200.0;

/// 曲别针按钮「展开 / 未展开」状态（App 的 ComposerState 持有）。
#[derive(Debug, Clone, Copy, Default)]
pub struct AttachMenuState {
    pub open: bool,
}

/// 附件菜单一帧的只读数据。
pub struct AttachMenuData<'a> {
    /// 七项的可见性（store::permissions::SendRights::attach() 的结果）。
    pub rights: &'a AttachRights,
    /// 清单需要 Telegram Premium 且当前不是 Premium：右侧画锁，点击给 PremiumRequired。
    pub premium_locked: bool,
}

/// 附件菜单产生的动作（调用方据此开文件对话框 / 打开投票面板 / toast）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachMenuAction {
    Photo,
    File,
    Music,
    Checklist,
    Poll,
    Contact,
    Location,
    /// 清单需要 Telegram Premium：只提示订阅，不发请求。
    PremiumRequired,
}

/// 菜单七项（顺序固定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachMenuItem {
    Photo,
    File,
    Music,
    Checklist,
    Poll,
    Contact,
    Location,
}

impl AttachMenuItem {
    /// 固定顺序。
    pub const ALL: [AttachMenuItem; 7] = [
        AttachMenuItem::Photo,
        AttachMenuItem::File,
        AttachMenuItem::Music,
        AttachMenuItem::Checklist,
        AttachMenuItem::Poll,
        AttachMenuItem::Contact,
        AttachMenuItem::Location,
    ];

    /// 本项是否渲染（item.hidden 的反面）。
    ///
    /// 判定只看 AttachRights：权限 / 会话类型 / 编辑态都已由 SendRights::attach()
    /// 算进这七个布尔值里，这里不再重复判会话类型（V1：入口可见性由数据层单一判定）。
    pub fn visible(self, rights: &AttachRights) -> bool {
        match self {
            AttachMenuItem::Photo => rights.photo,
            AttachMenuItem::File => rights.file,
            AttachMenuItem::Music => rights.music,
            AttachMenuItem::Checklist => rights.checklist,
            AttachMenuItem::Poll => rights.poll,
            AttachMenuItem::Contact => rights.contact,
            AttachMenuItem::Location => rights.location,
        }
    }

    /// 行文字。key 均 / 语言包，见 AGENTS.md §7.2。
    pub fn label(self) -> String {
        match self {
            AttachMenuItem::Photo => i18n::tr_owned("own.web.chat_photosandvideos_94da8493"),
            AttachMenuItem::File => i18n::tr("AttachDocument", "FilesDataUsage"),
            AttachMenuItem::Music => i18n::tr("AttachMusic", "AttachMusic"),
            AttachMenuItem::Checklist => i18n::tr("MessageTodoList", "MessageTodoList"),
            AttachMenuItem::Poll => i18n::tr("Poll", "PublicPoll"),
            AttachMenuItem::Contact => i18n::tr("AttachContact", "AttachContact"),
            AttachMenuItem::Location => i18n::tr("AttachLocation", "ChatLocation"),
        }
    }

    /// 行内线性图标。
    pub fn icon(self) -> Icon {
        match self {
            AttachMenuItem::Photo => Icon::Image,
            AttachMenuItem::File => Icon::FileText,
            AttachMenuItem::Music => Icon::Music,
            AttachMenuItem::Checklist => Icon::List,
            AttachMenuItem::Poll => Icon::BarChart2,
            AttachMenuItem::Contact => Icon::User,
            AttachMenuItem::Location => Icon::MapPin,
        }
    }
}

/// 可见项列表（纯函数，单测入口）。
pub fn visible_items(rights: &AttachRights) -> Vec<AttachMenuItem> {
    let mut items = Vec::with_capacity(AttachMenuItem::ALL.len());
    for item in AttachMenuItem::ALL {
        if item.visible(rights) {
            items.push(item);
        }
    }
    items
}

/// 选中某项后返回的动作（纯函数，单测入口）：锁着的清单只给订阅提示。
pub fn action_for(item: AttachMenuItem, premium_locked: bool) -> AttachMenuAction {
    match item {
        AttachMenuItem::Photo => AttachMenuAction::Photo,
        AttachMenuItem::File => AttachMenuAction::File,
        AttachMenuItem::Music => AttachMenuAction::Music,
        AttachMenuItem::Checklist => {
            if premium_locked {
                AttachMenuAction::PremiumRequired
            } else {
                AttachMenuAction::Checklist
            }
        }
        AttachMenuItem::Poll => AttachMenuAction::Poll,
        AttachMenuItem::Contact => AttachMenuAction::Contact,
        AttachMenuItem::Location => AttachMenuAction::Location,
    }
}

/// 画曲别针「展开 / 未展开」按钮；返回本帧结束时的展开态。
///
/// 点击时本函数就地翻转 state.open，返回值因此是「翻转后」的展开态。
/// 调用方用它和上一帧投影进来的展开态（InputContext.attach_menu_open）比较，
/// 不相等即本帧被点击；展开态的唯一持久持有者是 App 的 ComposerState。
/// 注意：不要把它当「是否被点击」的布尔用——菜单已展开时点一下会返回 false。
///
/// rect：按钮矩形（40pt 的圆，调用方按输入条布局给出）；
/// hovered_bg：调用方已判定按钮处于悬停态（例如整条输入胶囊的 hover 判定）。
pub fn button(ui: &mut Ui, state: &mut AttachMenuState, rect: Rect, hovered_bg: bool) -> bool {
    let response = ui.interact(
        rect,
        ui.scope_id().with("composer_attach_menu"),
        Sense::click(),
    );
    let hovered = hovered_bg || response.hovered();
    let radius = rect.width().min(rect.height()) * 0.5;
    if state.open {
        // 展开态底色。
        ui.painter()
            .circle_filled(rect.center(), radius, theme::hover_bg());
    } else if hovered {
        // 悬停底色（比展开态淡一档）。
        ui.painter()
            .circle_filled(rect.center(), radius, theme::secondary_button_hover());
    }
    let color = if state.open {
        theme::text_primary()
    } else {
        theme::text_muted()
    };
    icons::paint(
        ui,
        Icon::Paperclip,
        Rect::from_center_size(rect.center(), Vec2::splat(BUTTON_ICON)),
        color,
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        // 就地翻转，返回值 = 翻转后的展开态（调用方与本帧投影比较得点击）。
        state.open = !state.open;
    }
    state.open
}

/// 菜单宿主。
///
/// ContextMenu 内部装着 FnOnce 闭包，不满足 egui 临时数据要求的 Clone + Send + Sync，
/// 所以与发送身份列表 / 顶栏「更多」/ 右键菜单一致，用 thread_local 持有实例，
/// 跨越「点击打开」与后续帧的渲染。
struct AttachMenuHost {
    menu: ContextMenu,
    slot: Rc<RefCell<Option<AttachMenuAction>>>,
}

thread_local! {
    static HOST: RefCell<Option<AttachMenuHost>> = const { RefCell::new(None) };
}

/// 收起附件菜单（离开会话 / App 把展开态置 false 时调用）。
pub fn close() {
    HOST.with(|host| *host.borrow_mut() = None);
}

/// 附件菜单是否展开（宿主是否还在）。
pub fn is_open() -> bool {
    HOST.with(|host| host.borrow().is_some())
}

/// 画菜单面板；返回（本帧动作, 面板是否仍展开）。
///
/// anchor 是曲别针按钮的矩形，菜单按控件锚点自己决定向上 / 向下展开与左右对齐。
///
/// 第二项必须是「面板仍然展开」而不是「state 仍为 true」：面板自己关掉
/// （点外部 / Esc）时 state 会同步成 false，调用方据此回传 attach_menu_close，
/// 让 App 把展开态归零；否则下一帧会重新打开，表现为菜单关不掉。
pub fn panel(
    ui: &mut Ui,
    state: &mut AttachMenuState,
    data: &AttachMenuData<'_>,
    anchor: Rect,
) -> (Option<AttachMenuAction>, bool) {
    let ctx = ui.ctx().clone();
    if !state.open {
        close();
        return (None, false);
    }
    let items = visible_items(data.rights);
    if items.is_empty() {
        // 一项都不可见：没有菜单可弹（调用方本就不该画按钮，这里兜底）。
        state.open = false;
        close();
        return (None, false);
    }
    if !is_open() {
        open_menu(&ctx, &items, data.premium_locked, anchor);
    }
    let action: Option<AttachMenuAction> = HOST.with(|host| {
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
        return (Some(action), false);
    }
    // 菜单被点外部 / Esc 关掉：把展开态同步回来（调用方据此把 App 的展开态归零）。
    let still_open = is_open();
    if !still_open {
        state.open = false;
    }
    (None, still_open)
}

/// 按当前可见项建菜单并以控件锚点打开。
fn open_menu(ctx: &egui::Context, items: &[AttachMenuItem], premium_locked: bool, anchor: Rect) {
    let slot: Rc<RefCell<Option<AttachMenuAction>>> = Rc::new(RefCell::new(None));
    let mut menu = Menu::new().width(WIDTH);
    for item in items {
        let locked = *item == AttachMenuItem::Checklist && premium_locked;
        menu = menu.item(menu_entry(*item, locked, &slot));
    }
    // 与发送身份列表同款稳定 id：同一个控制器跨帧复用同一批 Area / ScrollArea id。
    let mut context_menu = ContextMenu::with_id(egui::Id::unique("tdeeeg-composer-attach-menu"));
    // 控件锚点：菜单按真实面板高决定贴按钮上方还是下方（输入胶囊在窗口底部，实际总是向上展开）。
    context_menu.open(ctx, menu, MenuAnchor::element(anchor));
    HOST.with(|host| {
        *host.borrow_mut() = Some(AttachMenuHost {
            menu: context_menu,
            slot,
        });
    });
}

/// 一行菜单项：左侧图标 + 文案；锁定项在行右侧追加 Premium 锁尾槽。
///
/// 锁定项的点击只落到 AttachMenuAction::PremiumRequired，不发任何 TDLib 请求。
fn menu_entry(
    item: AttachMenuItem,
    locked: bool,
    slot: &Rc<RefCell<Option<AttachMenuAction>>>,
) -> MenuItem {
    let action = action_for(item, locked);
    let slot = Rc::clone(slot);
    let entry = MenuItem::new(item.label(), move || {
        *slot.borrow_mut() = Some(action);
    })
    .icon(item.icon());
    if locked {
        // tgico premium-lock 图标 13pt，画在行右侧。
        entry.trailing_lock()
    } else {
        entry
    }
}
