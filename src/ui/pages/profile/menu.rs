//! 「更多」菜单 + 共享内容右键菜单。

use super::state::{
    ProfileCopyJsonKind, ProfileMenuItem, ProfileMenuRequest, ProfileOutcome, ProfileUiAction,
    ProfileUiState,
};
use crate::settings::Settings;
use crate::store::profile::{ProfileData, ProfileDialog, ProfileKind};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use eframe::egui::{self, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

// ── 共享内容右键菜单──────────

/// 共享内容行 / 宫格的右键入口：有 chat+message id 或 url 才请求菜单，否则不弹（规则）。
pub fn request_shared_menu(
    state: &mut ProfileUiState,
    position: Pos2,
    chat_id: Option<i64>,
    message_id: Option<i64>,
    url: Option<&str>,
) {
    let mut items = Vec::new();
    if let (Some(chat_id), Some(message_id)) = (chat_id, message_id) {
        if chat_id > 0 && message_id > 0 {
            items.push(ProfileMenuItem::ViewInChat {
                chat_id,
                message_id,
            });
        }
    }
    if let Some(url) = url.map(str::trim).filter(|url| !url.is_empty()) {
        items.push(ProfileMenuItem::OpenExternal(url.to_owned()));
    }
    if items.is_empty() {
        // 没有可执行项：不弹菜单，同时清掉上一帧的残留请求。
        state.menu_request = None;
        return;
    }
    state.menu_request = Some(ProfileMenuRequest { position, items });
}

struct SharedMenuHost {
    menu: crate::ui::components::context_menu::ContextMenu,
    /// 菜单项闭包把要执行的 ProfileUiAction 写这里，菜单关闭后由页面取走。
    action: Option<std::rc::Rc<std::cell::RefCell<Option<ProfileUiAction>>>>,
}

thread_local! {
    /// 资料页共享内容右键菜单宿主（与 chat_list 同一做法：ContextMenu 含 FnOnce，不能塞进 Clone 的 UI 状态）。
    static SHARED_MENU: std::cell::RefCell<Option<SharedMenuHost>> = const { std::cell::RefCell::new(None) };
}

/// 共享内容右键菜单是否展开（Android 系统返回键先收菜单再退资料页）。
pub(crate) fn is_open() -> bool {
    SHARED_MENU.with(|host| {
        host.borrow()
            .as_ref()
            .is_some_and(|host| host.menu.is_open())
    })
}

/// 关掉共享内容右键菜单（关闭资料页 / 切换资料时调用）。
pub(crate) fn close_shared_menu() {
    SHARED_MENU.with(|host| {
        if let Some(host) = host.borrow_mut().as_mut() {
            host.menu.close();
        }
        *host.borrow_mut() = None;
    });
}

fn build_shared_menu(
    items: &[ProfileMenuItem],
) -> (
    crate::ui::components::context_menu::Menu,
    std::rc::Rc<std::cell::RefCell<Option<ProfileUiAction>>>,
) {
    use crate::ui::components::context_menu::{Menu, MenuItem};
    let slot: std::rc::Rc<std::cell::RefCell<Option<ProfileUiAction>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let mut menu = Menu::new();
    for item in items {
        match item.clone() {
            ProfileMenuItem::ViewInChat {
                chat_id,
                message_id,
            } => {
                let slot = slot.clone();
                menu = menu.item(
                    MenuItem::new(
                        crate::i18n::tr("ViewInChat", "ShowInChat"),
                        move || {
                            *slot.borrow_mut() = Some(ProfileUiAction::JumpToMessage {
                                chat_id,
                                message_id,
                            });
                        },
                    )
                    .icon(Icon::Eye),
                );
            }
            ProfileMenuItem::OpenExternal(url) => {
                let slot = slot.clone();
                menu = menu.item(
                    MenuItem::new(crate::i18n::tr("OpenUrlTitle", "OpenUrlTitle"), move || {
                        *slot.borrow_mut() = Some(ProfileUiAction::OpenExternal(url));
                    })
                    .icon(Icon::ExternalLink),
                );
            }
        }
    }
    (menu, slot)
}

/// 每帧处理共享内容右键菜单：本帧请求 → 打开；已打开 → 渲染并取走被点击的动作。
pub(super) fn shared_context_menu(ui: &Ui, state: &mut ProfileUiState, out: &mut ProfileOutcome) {
    let ctx = ui.ctx();
    if let Some(request) = state.menu_request.take() {
        let (menu, slot) = build_shared_menu(&request.items);
        if !menu.is_empty() {
            SHARED_MENU.with(|host| {
                let mut host = host.borrow_mut();
                let host = host.get_or_insert_with(|| SharedMenuHost {
                    menu: crate::ui::components::context_menu::ContextMenu::new(),
                    action: None,
                });
                host.menu.open_at(ctx, menu, request.position);
                host.action = Some(slot);
            });
        }
    }
    let mut action: Option<ProfileUiAction> = None;
    SHARED_MENU.with(|host| {
        let mut host = host.borrow_mut();
        let Some(open) = host.as_mut() else {
            return;
        };
        let _ = open.menu.show(ctx);
        if let Some(run) = open.menu.take_action() {
            run();
        }
        if let Some(slot) = open.action.as_ref() {
            action = slot.borrow_mut().take();
        }
        if !open.menu.is_open() {
            *host = None;
        }
    });
    if let Some(action) = action {
        out.push(action);
    }
}

// ── 用户资料的「更多」菜单──────

/// 资料页「更多」菜单动作。只收录 App 已有接线的动作；其余 项
/// （保护内容 / 屏蔽 / 编辑联系人 / 删除联系人 / 发起秘密聊天）作为 integration
/// contract 由 App 后续接线后再放进菜单，避免出现点击没反应的死项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MoreMenuAction {
    StartSecretChat,
    Call,
    AutoDelete,
    ToggleProtectedContent,
    ToggleBlock,
    AddBotToGroup,
    EditContact,
    DeleteContact,
    CopyJson(ProfileCopyJsonKind),
}

pub(super) struct MoreMenuRow {
    pub(super) label: String,
    pub(super) icon: Icon,
    pub(super) action: MoreMenuAction,
    pub(super) divider_before: bool,
    /// danger 项（屏蔽 / 删除联系人）用红色文字。
    pub(super) danger: bool,
}

/// 「更多」菜单面板几何：与全局 ui::components::context_menu 的右键菜单一致（cm-menu 规格）。
const MORE_MENU_WIDTH: f32 = 220.0;
const MORE_MENU_ROW_H: f32 = 32.0;
const MORE_MENU_SEP_H: f32 = 9.0;
const MORE_MENU_PAD: f32 = 5.0;
/// 面板与视口边缘的最小距离（同 context_menu::SCREEN_MARGIN）。
const MORE_MENU_SCREEN_MARGIN: f32 = 6.0;

/// 用户/机器人资料的「更多」菜单内容（纯数据，便于单测）。
///
/// 分组与顺序：
/// 1. 发起秘密聊天（普通用户、非自己、非秘密聊天）；
/// 2. 添加到群组或频道（bot 的 can_join_groups，非官方支持账号）；
/// 3. 呼叫；
/// 4. 自动删除消息 + 保护内容（同一组）；
/// 5. 屏蔽 / 解除屏蔽；
/// 6. 编辑联系人 / 删除联系人（仅联系人）；
/// 7. 开发者：复制原始 chat / user / userFullInfo JSON（跟随开发者选项开关）。
///
/// 频道 / 群组走 App 的会话菜单，自己的资料页没有操作排，秘密聊天按 走 chatMode
/// 分支，所以这三类都返回空。
pub(super) fn more_menu_rows(data: &ProfileData, dev_copy_json: bool) -> Vec<MoreMenuRow> {
    // 群 / 频道走 App 的会话菜单（那里的「编辑群信息」项单独过 can_edit_chat_info）；
    // 自己的资料页 / 秘密聊天没有操作排。
    if data.is_chat_mode() || data.is_self() || data.kind == ProfileKind::Secret {
        return Vec::new();
    }
    let mut rows = Vec::new();
    // 1. 秘密聊天：`!isSelf && !isSecretChat && type === 'userTypeRegular'`。
    //    已注销 / bot / 官方支持账号都不是普通用户，这里按已有数据字段判定。
    if data.kind == ProfileKind::User && !data.deleted && !data.is_support {
        rows.push(MoreMenuRow {
            label: crate::i18n::tr("StartEncryptedChat", "发起秘密聊天"),
            icon: Icon::Lock,
            action: MoreMenuAction::StartSecretChat,
            divider_before: false,
            danger: false,
        });
    }
    // 2. botInviteLabel：isBot && !user.is_support && can_join_groups。
    let can_add_to_group = data.kind == ProfileKind::Bot
        && data
            .bot
            .as_ref()
            .map(|bot| bot.can_join_groups)
            .unwrap_or(false)
        && !data.is_support;
    if can_add_to_group {
        rows.push(MoreMenuRow {
            label: crate::i18n::tr("AddToGroupOrChannel", "添加到群组或频道"),
            icon: Icon::Plus,
            action: MoreMenuAction::AddBotToGroup,
            divider_before: !rows.is_empty(),
            danger: false,
        });
    }
    // 3. 呼叫：每个分组之间都有一条分隔线。
    rows.push(MoreMenuRow {
        label: crate::i18n::tr("Call", "Call"),
        icon: Icon::PhoneCall,
        action: MoreMenuAction::Call,
        divider_before: !rows.is_empty(),
        danger: false,
    });
    // 4. 自动删除 + 保护内容同组（之后连续两项）。
    rows.push(MoreMenuRow {
        label: crate::i18n::tr("AutoDeleteMessages", "AutoDeleteMessages"),
        icon: Icon::TimerReset,
        action: MoreMenuAction::AutoDelete,
        divider_before: true,
        danger: false,
    });
    // 保护内容是私聊能力：联系人列表直接进来时还没有 chat id，等 createPrivateChat
    // 回来（updates 同步 chat 字段）后菜单再出现这一项。
    if data.chat_id.is_some() && !data.deleted {
        rows.push(MoreMenuRow {
            label: if data.protected_content {
                crate::i18n::tr("EnableSharing", "允许分享")
            } else {
                crate::i18n::tr("DisableSharing", "禁止分享")
            },
            icon: Icon::Ban,
            action: MoreMenuAction::ToggleProtectedContent,
            divider_before: false,
            danger: false,
        });
    }
    // 5. 屏蔽 / 解除屏蔽（fullInfo.block_list 决定文案，未屏蔽时 danger 红字）。
    rows.push(MoreMenuRow {
        label: if data.blocked {
            crate::i18n::tr("Unblock", "解除屏蔽")
        } else {
            crate::i18n::tr("BlockContact", "Block")
        },
        icon: Icon::Ban,
        action: MoreMenuAction::ToggleBlock,
        divider_before: true,
        danger: !data.blocked,
    });
    // 6. 仅联系人显示「编辑 / 删除联系人」（`if (isContact)`）。
    if data.is_contact {
        rows.push(MoreMenuRow {
            label: crate::i18n::tr("EditContact", "EditContact"),
            icon: Icon::UserRound,
            action: MoreMenuAction::EditContact,
            divider_before: true,
            danger: false,
        });
        rows.push(MoreMenuRow {
            label: crate::i18n::tr("DeleteContact", "DeleteContact"),
            icon: Icon::Trash2,
            action: MoreMenuAction::DeleteContact,
            divider_before: false,
            danger: true,
        });
    }
    // 7. 开发者：复制原始 JSON（子菜单，egui 平铺成三项）。
    if dev_copy_json {
        let first = rows.len();
        for (label, kind) in [
            ("own.web.copy_chat_json_23573726", ProfileCopyJsonKind::Chat),
            ("own.web.copy_user_json_f1939de7", ProfileCopyJsonKind::User),
            ("own.web.copy_userfullinfo_json_acae8a3f", ProfileCopyJsonKind::UserFull),
        ] {
            let divider_before = rows.len() == first && first > 0;
            rows.push(MoreMenuRow {
                label: crate::i18n::tr_owned(label),
                icon: Icon::Copy,
                action: MoreMenuAction::CopyJson(kind),
                divider_before,
                danger: false,
            });
        }
    }
    rows
}

pub(super) fn more_menu_size(rows: &[MoreMenuRow]) -> Vec2 {
    let dividers = rows.iter().filter(|row| row.divider_before).count() as f32;
    Vec2::new(
        MORE_MENU_WIDTH,
        MORE_MENU_PAD * 2.0 + rows.len() as f32 * MORE_MENU_ROW_H + dividers * MORE_MENU_SEP_H,
    )
}

/// 点锚放置：优先在点击点右下方展开；右侧/下方放不下时向左/上翻转，
/// 最后把整个面板夹进视口（与 ui::components::context_menu::resolve_placement 同算法）。
pub(super) fn more_menu_placement(anchor: Pos2, size: Vec2, viewport: Rect) -> Pos2 {
    let margin = MORE_MENU_SCREEN_MARGIN;
    let fits_right = anchor.x + size.x + margin <= viewport.right();
    let fits_down = anchor.y + size.y + margin <= viewport.bottom();
    let mut pos = Pos2::new(
        if fits_right {
            anchor.x
        } else {
            anchor.x - size.x
        },
        if fits_down {
            anchor.y
        } else {
            anchor.y - size.y
        },
    );
    let min = viewport.min + Vec2::splat(margin);
    let max = Pos2::new(
        (viewport.right() - margin - size.x).max(min.x),
        (viewport.bottom() - margin - size.y).max(min.y),
    );
    pos.x = pos.x.clamp(min.x, max.x);
    pos.y = pos.y.clamp(min.y, max.y);
    pos
}

/// 资料区信息行的右键菜单（复制类条目）：面板规格与「更多」菜单一致。
///
/// 内容由 `info_card` 在右键时算好放进 `state.info_menu`（条目随行内容变化），
/// 这里只负责画与取走：点条目 → `ProfileUiAction::CopyText`（App 侧已有接线）。
pub(super) fn info_row_menu(ui: &Ui, state: &mut ProfileUiState, out: &mut ProfileOutcome) {
    let Some(request) = state.info_menu.as_ref() else {
        return;
    };
    if request.items.is_empty() {
        state.info_menu = None;
        return;
    }
    let position = request.position;
    let rows = request.items.len() as f32;
    let size = Vec2::new(
        MORE_MENU_WIDTH,
        MORE_MENU_PAD * 2.0 + rows * MORE_MENU_ROW_H,
    );
    let panel = Rect::from_min_size(
        more_menu_placement(position, size, ui.ctx().viewport_rect()),
        size,
    );
    let painter = ui.painter().clone();
    painter.rect_filled(panel, 10.0, theme::card_bg());
    painter.rect_stroke(
        panel,
        10.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let mut y = panel.top() + MORE_MENU_PAD;
    let mut picked: Option<String> = None;
    let labels: Vec<(String, String)> = request
        .items
        .iter()
        .map(|item| (item.label.clone(), item.value.clone()))
        .collect();
    for (index, (label, value)) in labels.iter().enumerate() {
        let row_rect = Rect::from_min_size(
            Pos2::new(panel.left() + MORE_MENU_PAD, y),
            Vec2::new(panel.width() - MORE_MENU_PAD * 2.0, MORE_MENU_ROW_H),
        );
        let resp = ui.interact(
            row_rect,
            ui.scope_id().with(("profile_info_menu_item", index)),
            Sense::click(),
        );
        if resp.hovered() {
            painter.rect_filled(row_rect, 6.0, theme::list_hover());
        }
        icons::paint(
            ui,
            Icon::Copy,
            Rect::from_min_size(
                Pos2::new(row_rect.left() + 8.0, row_rect.center().y - 8.0),
                Vec2::splat(16.0),
            ),
            theme::text_primary(),
        );
        let galley = painter.layout_no_wrap(
            label.clone(),
            FontId::proportional(13.0),
            theme::text_primary(),
        );
        painter.galley(
            Pos2::new(
                row_rect.left() + 34.0,
                row_rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            theme::text_primary(),
        );
        if resp.clicked() {
            picked = Some(value.clone());
        }
        y += MORE_MENU_ROW_H;
    }
    // 打开的那一帧不判「点外面」：右键的同一次释放就落在菜单外一点点也会被当成关闭。
    if state.info_menu_just_opened {
        state.info_menu_just_opened = false;
    } else {
        let escape = ui.input(|input| input.key_pressed(egui::Key::Escape));
        let scrolled = ui.input(|input| input.smooth_scroll_delta != Vec2::ZERO);
        let outside = ui.input(|input| {
            input.pointer.any_click()
                && input
                    .pointer
                    .interact_pos()
                    .map(|pos| !panel.contains(pos))
                    .unwrap_or(false)
        });
        if escape || scrolled || outside {
            state.info_menu = None;
            return;
        }
    }
    if let Some(value) = picked {
        state.info_menu = None;
        out.push(ProfileUiAction::CopyText(value));
    }
}

/// 在「更多」按钮的点击位置弹菜单；点外面 / Esc / 滚动收起。
pub(super) fn profile_more_menu(
    ui: &mut Ui,
    data: &ProfileData,
    state: &mut ProfileUiState,
    settings: &Settings,
    out: &mut ProfileOutcome,
) {
    if !state.more_open {
        return;
    }
    if state.dialog != ProfileDialog::None || data.is_chat_mode() {
        state.more_open = false;
        state.more_just_opened = false;
        return;
    }
    // TD_PROFILE_MORE=json：截图验收时强制显示开发者「复制原始 JSON」子项。
    let dev_copy_json = settings.debug_copy_json()
        || std::env::var("TD_PROFILE_MORE")
            .map(|value| value == "json")
            .unwrap_or(false);
    let rows = more_menu_rows(data, dev_copy_json);
    if rows.is_empty() {
        state.more_open = false;
        state.more_just_opened = false;
        return;
    }
    let Some(anchor) = state.more_anchor else {
        state.more_open = false;
        return;
    };
    // 放置与全局右键菜单的点锚一致：点击处向右下展开，放不下翻转，最后夹进视口。
    let size = more_menu_size(&rows);
    let panel = Rect::from_min_size(
        more_menu_placement(anchor, size, ui.ctx().viewport_rect()),
        size,
    );

    let painter = ui.painter().clone();
    painter.rect_filled(panel, 10.0, theme::card_bg());
    painter.rect_stroke(
        panel,
        10.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let mut y = panel.top() + MORE_MENU_PAD;
    let mut picked: Option<MoreMenuAction> = None;
    let mut picked_locked = false;
    // 禁用分享仅 Telegram Premium 可用：非会员保留入口并画锁，点击只提示订阅。
    let disable_sharing_locked = !data.protected_content
        && !crate::store::profile::can_disable_sharing(state.viewer_premium);
    for row in &rows {
        if row.divider_before {
            y += MORE_MENU_SEP_H * 0.5;
            painter.line_segment(
                [
                    Pos2::new(panel.left() + 10.0, y),
                    Pos2::new(panel.right() - 10.0, y),
                ],
                Stroke::new(1.0, theme::divider()),
            );
            y += MORE_MENU_SEP_H * 0.5;
        }
        let row_rect = Rect::from_min_size(
            Pos2::new(panel.left() + MORE_MENU_PAD, y),
            Vec2::new(panel.width() - MORE_MENU_PAD * 2.0, MORE_MENU_ROW_H),
        );
        let resp = ui.interact(
            row_rect,
            ui.scope_id()
                .with(("profile_more_item", row.label.as_str())),
            Sense::click(),
        );
        // 行样式沿用全局右键菜单：16pt 图标在左 8pt、13pt 文案在左 34pt、hover 圆角 6。
        if resp.hovered() {
            painter.rect_filled(row_rect, 6.0, theme::list_hover());
        }
        let row_color = if row.danger {
            theme::error()
        } else {
            theme::text_primary()
        };
        let locked =
            disable_sharing_locked && matches!(row.action, MoreMenuAction::ToggleProtectedContent);
        icons::paint(
            ui,
            row.icon,
            Rect::from_min_size(
                Pos2::new(row_rect.left() + 8.0, row_rect.center().y - 8.0),
                Vec2::splat(16.0),
            ),
            row_color,
        );
        let label =
            painter.layout_no_wrap(row.label.clone(), FontId::proportional(13.0), row_color);
        painter.galley(
            Pos2::new(
                row_rect.left() + 34.0,
                row_rect.center().y - label.size().y * 0.5,
            ),
            label,
            row_color,
        );
        if locked {
            // 与附件菜单的 Premium 锁同款：右侧 14pt 淡色锁标。
            icons::paint(
                ui,
                Icon::Lock,
                Rect::from_center_size(
                    Pos2::new(row_rect.right() - 15.0, row_rect.center().y),
                    Vec2::splat(14.0),
                ),
                theme::text_faint(),
            );
        }
        if resp.clicked() {
            picked = Some(row.action);
            picked_locked = locked;
        }
        y += MORE_MENU_ROW_H;
    }

    // 打开的那一帧不判「点外面」，否则同一次点击会立刻把菜单关掉。
    let just_opened = state.more_just_opened;
    state.more_just_opened = false;
    if !just_opened {
        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let scrolled = ui.input(|i| i.smooth_scroll_delta != Vec2::ZERO);
        let outside = ui.input(|i| {
            i.pointer.any_click()
                && i.pointer
                    .interact_pos()
                    .map(|pos| !panel.contains(pos))
                    .unwrap_or(false)
        });
        if escape || scrolled || outside {
            state.more_open = false;
            return;
        }
    }
    let Some(action) = picked else {
        return;
    };
    state.more_open = false;
    if picked_locked {
        eprintln!("[profile] 禁用分享需要 Telegram Premium，已拦截菜单点击");
        crate::ui::components::toast::warning(crate::i18n::tr(
            "PremiumNeeded",
            "需要订阅 Telegram 高级版",
        ));
        return;
    }
    match action {
        MoreMenuAction::StartSecretChat => out.push(ProfileUiAction::StartSecretChat(data.id)),
        MoreMenuAction::Call => out.push(ProfileUiAction::Call(data.chat_id)),
        MoreMenuAction::AutoDelete => {
            state.dialog = ProfileDialog::AutoDelete;
            out.push(ProfileUiAction::OpenDialog(ProfileDialog::AutoDelete));
        }
        MoreMenuAction::ToggleProtectedContent => {
            if data.protected_content {
                // 官方「允许分享」不弹确认：直接解除保护并返回聊天界面。
                out.push(ProfileUiAction::ToggleProtectedContent(false));
                out.back = true;
            } else {
                // 禁用分享先弹确认（三条限制说明）；确认后才由弹窗发 toggleChatHasProtectedContent。
                let dialog = ProfileDialog::ProtectedContent { enable: false };
                state.dialog = dialog;
                out.push(ProfileUiAction::OpenDialog(dialog));
            }
        }
        MoreMenuAction::ToggleBlock => out.push(ProfileUiAction::ToggleBlock {
            user_id: data.id,
            blocked: !data.blocked,
        }),
        MoreMenuAction::AddBotToGroup => out.push(ProfileUiAction::AddBotToGroup(data.id)),
        MoreMenuAction::EditContact => {
            // openEditContact：资料页内弹出改名对话框（保存走 SaveContact）。
            state.dialog = ProfileDialog::EditContact;
        }
        MoreMenuAction::DeleteContact => out.push(ProfileUiAction::DeleteContact(data.id)),
        MoreMenuAction::CopyJson(kind) => out.push(ProfileUiAction::CopyJson(kind)),
    }
}
