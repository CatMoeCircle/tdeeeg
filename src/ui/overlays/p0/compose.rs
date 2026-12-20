//! 新建类弹窗：新建聊天、创建群/频道、联系人选择、位置选择、清单。

use std::cell::RefCell;

use eframe::egui::{self, Rect, Sense, Ui, Vec2};

use crate::data::icons::Icon;

use crate::theme;
use crate::ui::components::settings_kit::{self, ModalChoice, ModalOutcome};
use crate::ui::components::widgets;
use crate::ui::pages::message::map_view;

use super::common::{contact_row, label, note, pos2, text_field, tr, visible_contacts};
use super::state::{
    format_coordinates, ChecklistDraft, ContactPickerDraft, CreateDraft, LocationDraft,
    NewChatDraft, P0Action, P0Data, LIVE_LOCATION_PERIODS, LIVE_PERIOD_OFF,
};

pub(super) fn render_new_chat(
    ctx: &egui::Context,
    draft: &mut NewChatDraft,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let draft_cell = RefCell::new(std::mem::take(draft));
    let actions_out = RefCell::new(Vec::new());
    let outcome = settings_kit::modal_dialog(
        ctx,
        "p0-new-chat",
        "own.web.new_chat_3da224c4",
        460.0,
        |ui| {
            let mut draft = draft_cell.borrow_mut();
            let mut actions = actions_out.borrow_mut();
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 8.0);
            text_field(
                &mut *ui,
                "new-chat-search",
                &mut draft.query,
                "Search",
                false,
                128,
                -1.0,
            );
            ui.horizontal(|ui| {
                if settings_kit::small_button(&mut *ui, &tr("NewGroup"), false) {
                    actions.push(P0Action::OpenNewGroup);
                }
                if settings_kit::small_button(&mut *ui, &tr("NewChannel"), false) {
                    actions.push(P0Action::OpenNewChannel);
                }
            });
            let contacts = visible_contacts(data.contacts, &draft.query);
            if contacts.is_empty() {
                note(
                    &mut *ui,
                    "own.overlays.o_contacts_found_c5d20645",
                    theme::text_muted(),
                );
            } else {
                for contact in contacts {
                    if contact_row(&mut *ui, contact, None) {
                        actions.push(P0Action::OpenChat(contact.id));
                    }
                }
            }
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if settings_kit::button(&mut *ui, &tr("Cancel"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    *draft = draft_cell.into_inner();
    actions.extend(actions_out.into_inner());
    outcome
}

pub(super) fn render_create(
    ctx: &egui::Context,
    draft: &mut CreateDraft,
    channel: bool,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let draft_cell = RefCell::new(std::mem::take(draft));
    let actions_out = RefCell::new(Vec::new());
    let outcome =
        settings_kit::modal_dialog(
            ctx,
            if channel {
                "p0-new-channel"
            } else {
                "p0-new-group"
            },
            if channel { "NewChannel" } else { "NewGroup" },
            512.0,
            |ui| {
                let mut draft = draft_cell.borrow_mut();
                ui.spacing_mut().item_spacing = Vec2::new(0.0, 12.0);
                label(
                    &mut *ui,
                    if channel {
                        "EnterChannelName"
                    } else {
                        "GroupName"
                    },
                );
                text_field(
                    &mut *ui,
                    "create-title",
                    &mut draft.title,
                    if channel {
                        "EnterChannelName"
                    } else {
                        "GroupName"
                    },
                    false,
                    128,
                    -1.0,
                );
                label(
                    &mut *ui,
                    if channel {
                        "DescriptionPlaceholder"
                    } else {
                        "DescriptionPlaceholder"
                    },
                );
                text_field(
                    &mut *ui,
                    "create-description",
                    &mut draft.description,
                    "DescriptionOptionalPlaceholder",
                    true,
                    255,
                    -1.0,
                );
                if !channel {
                    label(&mut *ui, "ChannelAddMembers");
                    text_field(
                        &mut *ui,
                        "create-member-search",
                        &mut draft.query,
                        "Search",
                        false,
                        128,
                        -1.0,
                    );
                    let contacts = visible_contacts(data.contacts, &draft.query);
                    for contact in contacts {
                        let selected = draft.members.contains(&contact.id);
                        if contact_row(&mut *ui, contact, Some(selected)) {
                            if selected {
                                draft.members.remove(&contact.id);
                            } else {
                                draft.members.insert(contact.id);
                            }
                        }
                    }
                    if draft.members.is_empty() {
                        note(
                            &mut *ui,
                            "own.overlays.o_members_selected_27615d88",
                            theme::text_faint(),
                        );
                    } else {
                        note(
                            &mut *ui,
                            &crate::i18n::tr_owned("own.overlays.members_selected_cd9f6983")
                                .replacen("{}", &draft.members.len().to_string(), 1),
                            theme::text_muted(),
                        );
                    }
                }
            },
            Some(|ui: &mut Ui| -> ModalChoice {
                if settings_kit::button(&mut *ui, &tr("AIEditorStyleCreate"), true) {
                    let draft = draft_cell.borrow();
                    if !draft.title.trim().is_empty() {
                        let mut actions = actions_out.borrow_mut();
                        if channel {
                            actions.push(P0Action::CreateChannel {
                                title: draft.title.trim().to_owned(),
                                description: draft.description.trim().to_owned(),
                            });
                        } else {
                            actions.push(P0Action::CreateGroup {
                                title: draft.title.trim().to_owned(),
                                description: draft.description.trim().to_owned(),
                                member_ids: draft.members.iter().copied().collect(),
                            });
                        }
                    }
                }
                if settings_kit::button(&mut *ui, &tr("Cancel"), false) {
                    ModalChoice::Close
                } else {
                    ModalChoice::None
                }
            }),
        );
    *draft = draft_cell.into_inner();
    actions.extend(actions_out.into_inner());
    outcome
}

pub(super) fn render_contact_picker(
    ctx: &egui::Context,
    chat_id: i64,
    draft: &mut ContactPickerDraft,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let draft_cell = RefCell::new(std::mem::take(draft));
    let actions_out = RefCell::new(Vec::new());
    let outcome = settings_kit::modal_dialog(
        ctx,
        "p0-contact-picker",
        "SelectContact",
        460.0,
        |ui| {
            let mut draft = draft_cell.borrow_mut();
            let mut actions = actions_out.borrow_mut();
            text_field(
                &mut *ui,
                "contact-search",
                &mut draft.query,
                "Search",
                false,
                128,
                -1.0,
            );
            ui.add_space(8.0);
            let contacts = visible_contacts(data.contacts, &draft.query);
            if contacts.is_empty() {
                note(
                    &mut *ui,
                    "own.overlays.o_contacts_found_c5d20645",
                    theme::text_muted(),
                );
            } else {
                for contact in contacts {
                    if contact_row(&mut *ui, contact, None) {
                        // 目标会话用弹窗打开时绑定的 chat_id（V1：不在 UI 里读实时选中会话）。
                        if let Some(action) = draft.send_action(chat_id, contact.id) {
                            actions.push(action);
                        }
                    }
                }
            }
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if settings_kit::button(&mut *ui, &tr("Cancel"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    *draft = draft_cell.into_inner();
    actions.extend(actions_out.into_inner());
    outcome
}

pub fn map_rect(container: Rect) -> Rect {
    Rect::from_min_size(
        container.min,
        Vec2::new(container.width(), container.height().min(240.0)),
    )
}

/// 地图右上角的缩放 / 拖动手柄（LocationPickerDialog 的 +/− 圆角钮）。
///
/// zoom 直接写回草稿：`map_view` 的 tile_key 含 zoom，下一帧就换一张新缩略图，
/// 不需要在这里手动发请求。
fn map_zoom_controls(ui: &mut Ui, map: Rect, draft: &mut LocationDraft) {
    let plus = Rect::from_center_size(
        pos2(map.right() - 20.0, map.top() + 20.0),
        Vec2::splat(32.0),
    );
    let minus = Rect::from_center_size(
        pos2(map.right() - 20.0, map.top() + 56.0),
        Vec2::splat(32.0),
    );
    if settings_kit::icon_button(
        ui,
        plus,
        "location-zoom-in",
        Icon::Plus,
        theme::text_muted(),
    ) {
        draft.zoom = (draft.zoom + 1).min(20);
    }
    if settings_kit::icon_button(
        ui,
        minus,
        "location-zoom-out",
        Icon::Minimize,
        theme::text_muted(),
    ) {
        draft.zoom = (draft.zoom - 1).max(13);
    }
    // 缩放级别角标（左下角）。
    widgets::text(
        ui,
        pos2(map.left() + 8.0, map.bottom() - 20.0),
        &format!("z{}", draft.zoom),
        11.0,
        theme::text_muted(),
    );
}

/// 实时位置三个档位的文案（15 分钟 / 1 小时 / 8 小时）。
///
/// 原 web 层 `locationShare.*` 已并入 `own.web.*`，这里直接写显式 key。
fn live_period_labels() -> Vec<String> {
    vec![
        tr("own.web.15_minutes_cfc1d0a5"),
        tr("own.web.1_hour_c8fb1c7a"),
        tr("own.web.8_hours_759ce53b"),
    ]
}

/// 地图下方的坐标行：左侧等宽字体坐标，右侧「我的位置」。
///
/// 两个控件都在**同一个 `ui.horizontal` 里按显式矩形**排：坐标用 `painter().text`
/// 直接画（等宽字体 + 固定基线，不受 `widgets::text` 的 emoji 混排影响），按钮走
/// `settings_kit::small_button`，中间的空隙由 `add_space` 按剩余宽度计算。
fn coordinate_row(ui: &mut Ui, draft: &mut LocationDraft) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        // 坐标文本：解析不出合法经纬度时给一句提示，而不是画 `NaN°`。
        let (text, color) = match draft.coordinates() {
            Some((latitude, longitude)) => (
                format_coordinates(latitude, longitude).unwrap_or_default(),
                theme::text_muted(),
            ),
            None => (
                crate::i18n::tr_owned("own.overlays.nter_a_valid_latitude_and_longitud_e57c1854")
                    .to_owned(),
                theme::error(),
            ),
        };
        let galley = ui
            .painter()
            .layout_no_wrap(text, theme::mono_font(12.0), color);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(galley.size().x, 32.0), Sense::hover());
        ui.painter().galley(
            pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
            galley,
            color,
        );
        // V2：只有真的能拿到账号自报位置时才画按钮；拿不到就整条不画，
        // 而不是放一个点了没反应的假按钮。
        let has_my_location = draft.my_location.coordinates().is_some();
        if has_my_location {
            ui.add_space((ui.available_width() - 96.0).max(0.0));
            if settings_kit::small_button(ui, &tr("own.web.my_location_68eacb03"), false) {
                draft.use_my_location();
            }
        }
    });
}

pub(super) fn render_location(
    ctx: &egui::Context,
    chat_id: i64,
    draft: &mut LocationDraft,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let _ = data;
    let draft_cell = RefCell::new(std::mem::take(draft));
    let actions_out = RefCell::new(Vec::new());
    let outcome = settings_kit::modal_dialog(
        ctx,
        "p0-location-picker",
        "AttachLocation",
        512.0,
        |ui| {
            let mut draft = draft_cell.borrow_mut();
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 10.0);
            let width = ui.available_width();
            // 真实地图底图：TDLib getMapThumbnailFile 的缩略图（请求 / 缓存 / 下载 /
            // 解码全部复用 map_view）。`show_static` 不注册点击热区 —— 这块矩形的
            // 指针留给下面的拖动交互，松手也不会被当成「打开外部地图」。
            //
            // 拖动 / 缩放只改草稿里的经纬度与 zoom：zoom 变化会换 tile_key，下一帧
            // 自动登记一条新请求（App 在 ui_bridge 里统一收集并发出）。
            let (lat, lng) = draft.coordinates().unwrap_or((39.9042, 116.4074));
            let shown = map_view::show_static(map_view::MapSpec {
                ui,
                width,
                latitude: lat,
                longitude: lng,
                zoom: draft.zoom,
                src_width: 0,
                src_height: 0,
                pin: map_view::PinKind::Dot,
                id_salt: "p0-location-picker",
            });
            let map = shown.rect;
            // 拖动：delta 换算沿用 LocationDraft::pan（Web Mercator 像素 → 经纬度）。
            let map_response =
                ui.interact(map, ui.scope_id().with("p0-location-map"), Sense::drag());
            if map_response.dragged() {
                draft.pan(map_response.drag_delta());
            }
            if map_response.hovered() || map_response.dragged() {
                ui.ctx().set_cursor_icon(if map_response.dragged() {
                    egui::CursorIcon::Grabbing
                } else {
                    egui::CursorIcon::Grab
                });
            }
            map_zoom_controls(ui, map, &mut draft);

            // 当前中心坐标（款：等宽字体、6 位小数）
            // 右侧是「我的位置」。
            coordinate_row(ui, &mut draft);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let total = ui.available_width();
                let width = (total - 12.0) * 0.5;
                ui.vertical(|ui| {
                    label(&mut *ui, "own.overlays.atitude_7e9f7787");
                    text_field(
                        &mut *ui,
                        "location-latitude",
                        &mut draft.latitude,
                        "own.overlays.atitude_7e9f7787",
                        false,
                        32,
                        width,
                    );
                });
                ui.vertical(|ui| {
                    label(&mut *ui, "own.overlays.ongitude_7cfa2fed");
                    text_field(
                        &mut *ui,
                        "location-longitude",
                        &mut draft.longitude,
                        "own.overlays.ongitude_7cfa2fed",
                        false,
                        32,
                        width,
                    );
                });
            });
            // 实时位置时长（TDLib inputMessageLiveLocation）。0 = 普通位置，
            // 三个档位都在 LiveLocation.live_period 的合法区间 60..=86400 内。
            label(&mut *ui, "AttachLiveLocation");
            let selected = LIVE_LOCATION_PERIODS
                .iter()
                .position(|period| *period == draft.live_period)
                .map(|index| index + 1)
                .unwrap_or(0);
            let mut choice = selected;
            let mut labels = vec![tr("own.web.static_dc9c5b57")];
            labels.extend(live_period_labels());
            let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            if settings_kit::pill_group(&mut *ui, "location-live-period", &label_refs, &mut choice)
            {
                draft.live_period = if choice == 0 {
                    LIVE_PERIOD_OFF
                } else {
                    LIVE_LOCATION_PERIODS[choice - 1]
                };
            }

            label(&mut *ui, "own.overlays.omment_optional_f946bf02");
            text_field(
                &mut *ui,
                "location-caption",
                &mut draft.caption,
                "own.overlays.omment_optional_f946bf02",
                false,
                255,
                -1.0,
            );
            // 经纬度非法时坐标行已经把提示染成错误色（`coordinate_row`），
            // 这里不再重复第三遍同样的文字。
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if settings_kit::button(&mut *ui, &tr("WalletSend"), true) {
                let draft = draft_cell.borrow();
                // 目标会话是弹窗打开时绑定的 chat_id；经纬度非法 / 无会话时不产生动作。
                if let Some(action) = draft.send_action(chat_id) {
                    actions_out.borrow_mut().push(action);
                }
            }
            if settings_kit::button(&mut *ui, &tr("Cancel"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    *draft = draft_cell.into_inner();
    actions.extend(actions_out.into_inner());
    outcome
}

pub(super) fn render_checklist(
    ctx: &egui::Context,
    chat_id: i64,
    draft: &mut ChecklistDraft,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let draft_cell = RefCell::new(std::mem::take(draft));
    let actions_out = RefCell::new(Vec::new());
    let outcome = settings_kit::modal_dialog(
        ctx,
        "p0-checklist-create",
        "TodoTitle",
        512.0,
        |ui| {
            let mut draft = draft_cell.borrow_mut();
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 10.0);
            // 非 Premium：正文顶部一条琥珀提示。
            // 入口虽然已经锁了菜单，弹窗仍要能自证；提示条颜色走 theme::warning_soft()，
            // 不写死 #fef3c7（§6.1）。
            if super::state::checklist_premium_banner(data.is_premium).is_some() {
                let message = crate::i18n::tr_owned("own.web.attachment_todoneedspremium_4f1ee47b");
                let wrap = (ui.available_width() - 28.0).max(80.0);
                let galley = ui.painter().layout(
                    message,
                    egui::FontId::proportional(12.0),
                    theme::warning(),
                    wrap,
                );
                let (banner, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), galley.size().y + 20.0),
                    Sense::hover(),
                );
                ui.painter().rect_filled(
                    banner,
                    egui::CornerRadius::same(10),
                    theme::warning_soft(),
                );
                ui.painter().galley(
                    pos2(banner.left() + 14.0, banner.top() + 10.0),
                    galley,
                    theme::warning(),
                );
            }
            label(&mut *ui, "AccDescrIVTitle");
            text_field(
                &mut *ui,
                "checklist-title",
                &mut draft.title,
                "TodoTitlePlaceholder",
                false,
                255,
                -1.0,
            );
            label(&mut *ui, "TodoTaskPlaceholder");
            // 行级临时状态（待聚焦行 / emoji 弹层）放 egui 内存：ChecklistDraft 要参与
            // P0Dialog 的 PartialEq 比较，塞不进不实现 Eq 的 PickerState。
            let pending_focus_id = egui::Id::unique("p0-checklist-pending-focus");
            let picker_id = egui::Id::unique("p0-checklist-emoji-picker");
            let picker_row_id = egui::Id::unique("p0-checklist-emoji-row");
            let mut pending_focus = ui
                .ctx()
                .data_mut(|store| store.remove_temp::<usize>(pending_focus_id));
            let mut remove = None;
            let mut move_task: Option<(usize, bool)> = None;
            let mut enter_after: Option<usize> = None;
            let mut open_picker: Option<(usize, Rect)> = None;
            let mut focus_next: Option<usize> = None;
            let count = draft.tasks.len().max(1);
            for index in 0..count {
                if draft.tasks.len() <= index {
                    draft.tasks.push(String::new());
                }
                // 显式 Id：TextEdit 的 id_salt 是由内层 scope 派生的，行内拿不到；这里
                // 从内容区这一层派生，emoji 插入时才能用同一个 Id 取回光标。
                let field_id = ui.make_persistent_id(("checklist-task-field", index));
                let focused = ui.memory(|memory| memory.has_focus(field_id));
                // Enter / Backspace 只在这一行有焦点时接管，且**先于** TextEdit 消费事件：
                // 单行 TextEdit 收到 Enter 会主动失焦，先吃掉它才能把焦点交给新行。
                let mut enter = false;
                let mut backspace = false;
                if focused {
                    // 输入法组词期间的 Backspace 属于候选词操作，不能当删行（款判断）。
                    let composing = ui.ctx().input(|input| {
                        input.events.iter().any(|event| {
                            matches!(
                                event,
                                egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) if !text.is_empty()
                            )
                        })
                    });
                    let removable = draft.tasks.len() > 1;
                    let blank = draft.tasks[index].is_empty();
                    ui.ctx().input_mut(|input| {
                        enter = input.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                        if removable && blank && !composing {
                            backspace =
                                input.consume_key(egui::Modifiers::NONE, egui::Key::Backspace);
                        }
                    });
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let removable = draft.tasks.len() > 1;
                    // 计数器只在聚焦行出现，避免每行都堆一列数字。
                    let counter_w = if focused { 48.0 } else { 0.0 };
                    let buttons_w = 28.0 + 22.0 + 22.0 + if removable { 22.0 } else { 0.0 };
                    let children = 4 + usize::from(focused) + usize::from(removable);
                    let field_w = (ui.available_width()
                        - buttons_w
                        - counter_w
                        - 6.0 * (children.saturating_sub(1)) as f32)
                        .max(120.0);
                    egui::Frame::new()
                        .fill(theme::composer_surface())
                        .stroke(egui::Stroke::new(1.0, theme::divider()))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width((field_w - 22.0).max(60.0));
                            let field = ui.add(
                                egui::TextEdit::singleline(&mut draft.tasks[index])
                                    .id(field_id)
                                    .hint_text(tr("TodoTaskPlaceholder"))
                                    .font(egui::FontId::proportional(14.0))
                                    .text_color(theme::text_primary())
                                    .char_limit(ChecklistDraft::TASK_CHAR_LIMIT)
                                    .desired_width((field_w - 42.0).max(60.0)),
                            );
                            // 行是这一帧才画出来的，「请求聚焦」不能早于它存在。
                            if pending_focus == Some(index) {
                                field.request_focus();
                                pending_focus = None;
                            }
                        });
                    if focused {
                        let used = draft.tasks[index].chars().count();
                        let text = format!("{used}/{}", ChecklistDraft::TASK_CHAR_LIMIT);
                        let galley = ui.painter().layout_no_wrap(
                            text,
                            egui::FontId::proportional(11.0),
                            theme::text_faint(),
                        );
                        let (slot, _) =
                            ui.allocate_exact_size(Vec2::new(48.0, 28.0), Sense::hover());
                        ui.painter().galley(
                            pos2(
                                slot.right() - galley.size().x,
                                slot.center().y - galley.size().y * 0.5,
                            ),
                            galley,
                            theme::text_faint(),
                        );
                    }
                    let (emoji_rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                    if settings_kit::icon_button(
                        &*ui,
                        emoji_rect,
                        &format!("checklist-emoji-{index}"),
                        Icon::Smile,
                        theme::text_muted(),
                    ) {
                        open_picker = Some((index, emoji_rect));
                    }
                    // 拖动排序在本端没有基元（attachments/tray.rs 顶部注释写明未实现），
                    // 用上移 / 下移替代：边界行不画可点按钮，只留一个淡化的箭头占位。
                    let (up_rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                    if index > 0 {
                        if settings_kit::icon_button(
                            &*ui,
                            up_rect,
                            &format!("checklist-up-{index}"),
                            Icon::ArrowUp,
                            theme::text_muted(),
                        ) {
                            move_task = Some((index, true));
                        }
                    } else {
                        crate::ui::components::icons::paint(
                            &*ui,
                            Icon::ArrowUp,
                            up_rect.shrink(4.0),
                            theme::text_faint().gamma_multiply(0.5),
                        );
                    }
                    let (down_rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                    if index + 1 < draft.tasks.len() {
                        if settings_kit::icon_button(
                            &*ui,
                            down_rect,
                            &format!("checklist-down-{index}"),
                            Icon::ArrowDown,
                            theme::text_muted(),
                        ) {
                            move_task = Some((index, false));
                        }
                    } else {
                        crate::ui::components::icons::paint(
                            &*ui,
                            Icon::ArrowDown,
                            down_rect.shrink(4.0),
                            theme::text_faint().gamma_multiply(0.5),
                        );
                    }
                    if removable {
                        let (remove_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                        if settings_kit::icon_button(
                            &*ui,
                            remove_rect,
                            &format!("checklist-remove-{index}"),
                            Icon::Close,
                            theme::text_muted(),
                        ) {
                            remove = Some(index);
                        }
                    }
                });
                // 插入 / 删除都推迟到循环外：边遍历边改 tasks 会让后面的下标错位。
                if enter {
                    enter_after = Some(index);
                }
                if backspace {
                    remove = Some(index);
                }
            }
            if let Some((index, up)) = move_task {
                // 只有真能移动的行才画可点按钮，这里必定成功；返回值留给单测断言。
                let _ = if up {
                    draft.move_task_up(index)
                } else {
                    draft.move_task_down(index)
                };
            }
            if let Some(index) = enter_after {
                let insert_at = (index + 1).min(draft.tasks.len());
                draft.tasks.insert(insert_at, String::new());
                focus_next = Some(insert_at);
            }
            if let Some(index) = remove {
                if draft.tasks.len() > 1 && index < draft.tasks.len() {
                    draft.tasks.remove(index);
                    focus_next = Some(index.saturating_sub(1));
                }
            }
            if let Some(index) = focus_next {
                // 新行 / 上一行这一帧还没画（或是被删了），下一帧画到它时再请焦点。
                ui.ctx()
                    .data_mut(|store| store.insert_temp(pending_focus_id, index));
            }
            // emoji 弹层：复用 emoji_picker，状态存 egui 内存（不动 P0Ui）。
            if let Some((index, anchor)) = open_picker {
                let mut picker = crate::ui::overlays::emoji_picker::PickerState::new(
                    crate::ui::overlays::emoji_picker::Host::Folder,
                );
                picker.set_anchor(Some(anchor));
                // 「最近使用」在本端没有持久化，直接落到表情分类，避免打开就是空态。
                picker.category = crate::data::emoji::EmojiCategory::SmileysPeople;
                ui.ctx()
                    .data_mut(|store| store.insert_temp(picker_id, picker));
                ui.ctx()
                    .data_mut(|store| store.insert_temp(picker_row_id, index));
            }
            let picker = ui.ctx().data(|store| {
                store.get_temp::<crate::ui::overlays::emoji_picker::PickerState>(picker_id)
            });
            if let Some(mut picker) = picker {
                let picker_actions = crate::ui::overlays::emoji_picker::show_overlay(
                    ui.ctx(),
                    &mut picker,
                    &crate::ui::overlays::emoji_picker::PickerOptions::default(),
                );
                let mut close = false;
                for action in picker_actions {
                    match action {
                        crate::ui::overlays::emoji_picker::Action::Select { value, .. } => {
                            if let crate::data::emoji::EmojiRef::Unicode(emoji) = value {
                                let row = ui
                                    .ctx()
                                    .data(|store| store.get_temp::<usize>(picker_row_id))
                                    .unwrap_or(0);
                                let target = ui.make_persistent_id(("checklist-task-field", row));
                                // 光标：从 TextEdit 的内存状态取字符下标；点过别处 / 从没
                                // 聚焦过就取不到，此时按追加末尾处理。
                                let cursor = egui::TextEdit::load_state(ui.ctx(), target)
                                    .and_then(|state| state.cursor.char_range())
                                    .map(|range| usize::from(range.primary.index));
                                if let Some(at) = draft.insert_task_emoji(row, &emoji, cursor) {
                                    // 把光标挪到插入内容之后，接着打字不会插到 emoji 前面。
                                    if let Some(mut state) =
                                        egui::TextEdit::load_state(ui.ctx(), target)
                                    {
                                        state.cursor.set_char_range(Some(
                                            egui::text::CCursorRange::one(
                                                egui::text::CCursor::new(at),
                                            ),
                                        ));
                                        egui::TextEdit::store_state(ui.ctx(), target, state);
                                    }
                                    ui.ctx()
                                        .data_mut(|store| store.insert_temp(pending_focus_id, row));
                                }
                            }
                            close = true;
                        }
                        crate::ui::overlays::emoji_picker::Action::Close => close = true,
                        // 搜索 / 分类 / 皮肤 / 加载更多都由 picker 自己维护，宿主不用管。
                        _ => {}
                    }
                }
                if close {
                    ui.ctx().data_mut(|store| {
                        store.remove::<crate::ui::overlays::emoji_picker::PickerState>(picker_id)
                    });
                } else {
                    ui.ctx()
                        .data_mut(|store| store.insert_temp(picker_id, picker));
                }
            }
            if settings_kit::small_button(&mut *ui, &tr("添加任务"), false) {
                draft.tasks.push(String::new());
                ui.ctx()
                    .data_mut(|store| store.insert_temp(pending_focus_id, draft.tasks.len() - 1));
            }
            // 两个 TDLib 开关
            // 复用设置页现成开关行，不再手画。
            ui.add_space(4.0);
            settings_kit::switch_card(
                &mut *ui,
                &crate::i18n::tr("TodoAllowAddingTasks", "允许其他人添加任务"),
                "own.overlays.et_other_participants_add_tasks_to_b2d743ce",
                &mut draft.others_can_add_tasks,
                Vec2::new(40.0, 24.0),
            );
            settings_kit::switch_card(
                &mut *ui,
                &crate::i18n::tr("TodoAllowMarkingDone", "允许其他人标记完成"),
                "own.overlays.et_other_participants_mark_tasks_a_572efcb5",
                &mut draft.others_can_mark_tasks_as_done,
                Vec2::new(40.0, 24.0),
            );
            if !draft.is_valid() {
                if let Some(error) = draft.validation_error() {
                    note(&mut *ui, error, theme::text_faint());
                }
            }
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            if settings_kit::button(&mut *ui, &tr("WalletSend"), true) {
                let draft = draft_cell.borrow();
                // 目标会话是弹窗打开时绑定的 chat_id；两个开关原样带进动作。
                if let Some(action) = draft.send_action(chat_id) {
                    actions_out.borrow_mut().push(action);
                }
            }
            if settings_kit::button(&mut *ui, &tr("Cancel"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    *draft = draft_cell.into_inner();
    actions.extend(actions_out.into_inner());
    outcome
}
