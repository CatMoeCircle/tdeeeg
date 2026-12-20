//! 页面骨架与分区可见性判定：主编辑页 / 二级页的页头、正文、路由分派。
//!
//! 包含 group_edit_page（页面入口）、web_page_header / web_page_body / 三种页头按钮、
//! root_page（设置总览）、sub_page（13 个二级页分派）、save_current_page，
//! 以及 shows_* 系列可见性判定与摘要文案。

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Layout, Margin, Pos2, Rect, Sense, Ui, Vec2,
};

use super::appearance::{appearance_page, direct_messages_page, topics_page};
use super::dialogs::confirm_dialog;
use super::invite_boost::{boost_page, invite_links_page};
use super::overview::{hero_card, leave_or_delete_card, management_section, settings_section};
use super::permissions::{event_log_page, permissions_page};
use super::prims::{error_row, loading_skeleton, section_end, section_title};
use super::state::{GroupEditAction, GroupEditOutcome, GroupEditState};
use super::stats::{reactions_page, stats_page};
use super::type_link::{linked_chat_page, member_page, type_page};
use super::types::{GroupEditData, GroupEditPage, InviteLinkDraft, TopicsLayout};

/// 渲染编辑页（持有状态版）：返回动作供 App 接线。
pub fn group_edit_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
) -> GroupEditOutcome {
    state.sync(data);
    let mut out = GroupEditOutcome::default();
    match state.page {
        GroupEditPage::Root => root_page(ui, data, state, &mut out),
        page => sub_page(ui, data, state, page, &mut out),
    }
    // 列表行右键菜单 / 管理员权限弹窗是跨页共用的，统一在页面壳之后处理：
    // 菜单先产动作，页面内弹窗类的动作就地消费，最后由权限弹窗渲染草稿。
    super::menu::group_edit_menu(ui, state, &mut out);
    super::menu::consume_page_local_actions(data, state, &mut out);
    super::dialogs::admin_rights_dialog(ui, data, state, &mut out);
    out
}

// ── 页面壳（13 个页面共用）────────────────────────────────────

/// 页头：`div.p-4 border-b border-gray-200 dark:border-gray-800 flex
/// items-center gap-3 shrink-0`，高 68（p-4 32 + 36 控件）；左侧返回圆钮 36
/// （p-2 + ChevronLeft 20 gray-500，hover 浅底）、标题 text-lg（18）左对齐
/// flex-1、右侧可选动作。返回是否点了返回。
pub(super) fn web_page_header(ui: &mut Ui, title: &str, add_right: impl FnOnce(&mut Ui)) -> bool {
    let width = ui.available_width();
    // Android 竖屏无顶部栏：状态栏高度计入页头，返回钮 / 标题 / 右侧动作落在状态栏下沿。
    let top_safe = crate::ui::top_safe_inset(ui.ctx());
    let (header, _) = ui.allocate_exact_size(
        Vec2::new(width, super::prims::HEADER_H + top_safe),
        Sense::hover(),
    );
    // border-b：底部 1px（header 用 gray-200 / gray-800）。
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(header.left(), header.bottom() - 1.0),
            Vec2::new(width, 1.0),
        ),
        0.0,
        theme::divider(),
    );
    let cy = (header.top() + top_safe + header.bottom() - 1.0) * 0.5;
    // 返回钮：p-2 rounded-full hover:bg-gray-100 + w-5 h-5 ChevronLeft gray-500。
    let back_rect = Rect::from_center_size(
        Pos2::new(header.left() + 16.0 + 18.0, cy),
        Vec2::splat(36.0),
    );
    let back = ui.interact(
        back_rect,
        ui.scope_id().with("group_edit_header_back"),
        Sense::click(),
    );
    if back.hovered() {
        ui.painter()
            .circle_filled(back_rect.center(), 18.0, theme::list_hover());
    }
    icons::paint(
        ui,
        Icon::ChevronLeft,
        Rect::from_center_size(back_rect.center(), Vec2::splat(20.0)),
        theme::text_muted(),
    );
    // 右侧动作区（右到左布局，最多 360 宽）。
    let mut actions = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                Pos2::new(header.right() - 16.0 - 360.0, header.top() + top_safe),
                Pos2::new(header.right() - 16.0, header.bottom() - 1.0),
            ))
            .layout(Layout::right_to_left(Align::Center)),
    );
    // 动作区 flex gap-3：药丸与保存钮间距 12。
    actions.spacing_mut().item_spacing.x = 12.0;
    add_right(&mut actions);
    let actions_left = if actions.min_rect().width() > 1.0 {
        actions.min_rect().left()
    } else {
        header.right() - 16.0
    };
    drop(actions);
    // 标题 flex-1：左 16 + 返回 36 + gap-3 12 = 64；右侧让出动作区 + gap 12。
    let title_x = header.left() + 16.0 + 36.0 + 12.0;
    let title_max = (actions_left - 12.0 - title_x).max(40.0);
    // text-lg font-semibold：18 semibold，行高 28 → 顶部 cy - 14。
    super::prims::truncate_font(
        ui,
        Pos2::new(title_x, cy - 14.0),
        title,
        theme::medium_font(18.0),
        theme::text_primary(),
        title_max,
    );
    back.clicked()
}

/// 正文：`flex-1 overflow-y-auto custom-scrollbar p-6`（四周 24、全宽无上限；
/// 区块之间 24 由 section_end 提供）。正文用全宽，不用 settings_kit 的 672pt 内容列。
pub(super) fn web_page_body(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    add: impl FnOnce(&mut Ui),
) {
    crate::ui::components::touch_scroll::prepare(ui, id_salt);
    crate::ui::components::touch_scroll::vertical(id_salt)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // flex-1 overflow-y-auto p-6，正文全宽 24 内边距（无内容列上限）。
            egui::Frame::new()
                .inner_margin(Margin::same(super::prims::BODY_PAD as i8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    add(ui);
                });
            ui.add_space(crate::ui::bottom_scroll_pad(ui));
        });
}

/// 主按钮：`px-4 py-2 rounded-lg text-sm bg-blue-500` →
/// 36 高、圆角 8、文字 14（在右到左布局里调用）。
pub(super) fn web_primary_button(ui: &mut Ui, label: &str) -> bool {
    // px-4 py-2 rounded-lg text-sm font-medium → 36 高 / 圆角 8。
    let g = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned(label),
        theme::medium_font(14.0),
        theme::on_brand(),
    );
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 32.0, 36.0), Sense::click());
    let fill = if resp.hovered() {
        theme::brand_hover()
    } else {
        theme::brand()
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::on_brand(),
    );
    resp.clicked()
}

/// 页头小实心按钮（邀请链接「新建链接」：`px-3 py-1.5 rounded-lg
/// bg-blue-500 text-white text-sm`，32 高）。
pub(super) fn web_header_filled_button(ui: &mut Ui, label: &str) -> bool {
    // px-3 py-1.5 rounded-lg text-sm font-medium → 30 高 / 圆角 8。
    let g = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned(label),
        theme::medium_font(14.0),
        theme::on_brand(),
    );
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 24.0, 30.0), Sense::click());
    let fill = if resp.hovered() {
        theme::brand_hover()
    } else {
        theme::brand()
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::on_brand(),
    );
    resp.clicked()
}

/// 页头 Boost 等级药丸（px-2 py-0.5 rounded-full text-[11px] font-semibold
/// bg-blue-500/10 text-blue-500，20 高）。
pub(super) fn web_header_pill(ui: &mut Ui, label: &str) {
    let g = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned(label),
        theme::medium_font(11.0),
        theme::brand(),
    );
    let (rect, _) = ui.allocate_exact_size(Vec2::new(g.size().x + 16.0, 20.0), Sense::hover());
    let fill = Color32::from_rgba_unmultiplied(
        theme::brand().r(),
        theme::brand().g(),
        theme::brand().b(),
        26,
    );
    ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::brand(),
    );
}

/// 页头图标钮（统计页刷新：`p-2 rounded-full` + `w-4 h-4`，32 圆钮）。
pub(super) fn web_header_icon_button(ui: &mut Ui, icon: Icon) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .circle_filled(rect.center(), 16.0, theme::list_hover());
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
        theme::text_muted(),
    );
    resp.clicked()
}

// ── 主编辑页─────────────────────────

pub(super) fn root_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    out: &mut GroupEditOutcome,
) {
    let mut save = false;
    // 只有 canChangeInfo 时页头右侧才有保存按钮。
    let back = web_page_header(ui, &data.kind.edit_title(), |right| {
        if data.can_change_info {
            save = web_primary_button(right, &crate::i18n::tr("Save", "Save"));
        }
    });
    if back {
        out.push(GroupEditAction::Back);
        return;
    }
    if save {
        if state.title_valid() {
            state.title_error = false;
            if state.title_dirty(data) {
                out.push(GroupEditAction::SaveTitle(state.title.trim().to_owned()));
            }
            if state.about_dirty(data) {
                out.push(GroupEditAction::SaveDescription(
                    state.about.trim().to_owned(),
                ));
            }
            // save()：标题 / 简介按脏检查提交，历史可见性只要 shows_history_row
            // 就随整套提交（只切开关、标题简介没变也会发请求）。
            if shows_history_row(data) {
                out.push(GroupEditAction::SaveHistoryVisible(state.history_visible));
            }
        } else {
            // 标题为空时 toast.warning(groupEdit.titleRequired)，不是行内红字。
            state.title_error = true;
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.web.groupedit_titlerequired_faa680db",
            ));
        }
    }

    web_page_body(ui, ("group_edit_root", data.chat_id), |ui| {
        let info_header = if data.kind.is_channel() {
            crate::i18n::tr_owned("EventLogFilterChannelInfo")
        } else {
            crate::i18n::tr_owned("EventLogFilterGroupInfo")
        };
        section_title(ui, &info_header);
        hero_card(ui, data, state, out);
        section_end(ui);
        if shows_settings_section(data) {
            section_title(
                ui,
                &crate::i18n::tr_owned("ChatSettings"),
            );
            settings_section(ui, data, state, out);
            section_end(ui);
        }
        section_title(
            ui,
            &crate::i18n::tr_owned("own.web.groupedit_management_6ef91d7a"),
        );
        management_section(ui, data, state, out);
        section_end(ui);
        leave_or_delete_card(ui, data, state);
        if data.loading {
            ui.add_space(24.0);
            loading_skeleton(ui, 5, false);
        } else if let Some(error) = &data.load_error {
            ui.add_space(24.0);
            error_row(ui, error);
        }
    });
    confirm_dialog(ui, data, state, out);
}

pub(super) fn sub_page(
    ui: &mut Ui,
    data: &GroupEditData,
    state: &mut GroupEditState,
    page: GroupEditPage,
    out: &mut GroupEditOutcome,
) {
    let mut save = false;
    let mut create_invite = false;
    let mut refresh_stats = false;
    let header_title = page.title(data.kind);
    let back = match page {
        // 邀请链接页头右侧：`px-3 py-1.5 rounded-lg bg-blue-500 text-white text-sm`。
        GroupEditPage::InviteLinks => web_page_header(ui, &header_title, |right| {
            create_invite = web_header_filled_button(
                right,
                &crate::i18n::tr_owned("Create"),
            );
        }),
        // 外观页头右侧：Boost 等级药丸 + 保存钮。
        GroupEditPage::Appearance => web_page_header(ui, &header_title, |right| {
            // 右到左：保存钮最右，Boost 等级药丸在其左侧。
            save = web_primary_button(right, &crate::i18n::tr("Save", "Save"));
            let label = format!(
                "{} {}",
                crate::i18n::tr_owned("BoostsLevel2"),
                data.boost_level
            );
            web_header_pill(right, &label);
        }),
        // 统计页头右侧：圆形刷新钮（p-2 + RefreshCw w-4 h-4）。
        GroupEditPage::Stats => web_page_header(ui, &header_title, |right| {
            refresh_stats = web_header_icon_button(right, Icon::RefreshCw);
        }),
        _ => {
            if page.has_save() {
                web_page_header(ui, &header_title, |right| {
                    save = web_primary_button(right, &crate::i18n::tr("Save", "Save"));
                })
            } else {
                web_page_header(ui, &header_title, |_| {})
            }
        }
    };
    if back {
        state.page = GroupEditPage::Root;
        // 离开二级页时收起可能还开着的行菜单（避免菜单挂在不存在的行上）。
        super::menu::close();
        out.push(GroupEditAction::BackToRoot);
        return;
    }
    if save {
        save_current_page(state, page, out);
    }
    if create_invite {
        // 新建链接不再直接发默认参数请求：先打开参数弹窗（名称 / 人数 / 有效期 / 审批）。
        state.invite_edit = Some(InviteLinkDraft::default());
    }
    if refresh_stats {
        out.push(GroupEditAction::Retry);
    }
    web_page_body(
        ui,
        ("group_edit_sub", page as usize, data.chat_id),
        |ui| match page {
            GroupEditPage::Type => type_page(ui, data, state, out),
            GroupEditPage::LinkedChat => linked_chat_page(ui, data, state, out),
            GroupEditPage::Permissions => permissions_page(ui, data, state, out),
            GroupEditPage::Admins => member_page(ui, data, &data.admins, page, state, out),
            GroupEditPage::Members => member_page(ui, data, &data.members, page, state, out),
            GroupEditPage::Blacklist => member_page(ui, data, &data.banned, page, state, out),
            GroupEditPage::EventLog => event_log_page(ui, data, out),
            GroupEditPage::Appearance => appearance_page(ui, data, state, out),
            GroupEditPage::DirectMessages => direct_messages_page(ui, data, state, out),
            GroupEditPage::Topics => topics_page(ui, data, state, out),
            GroupEditPage::InviteLinks => invite_links_page(ui, data, state, out),
            GroupEditPage::Boost => boost_page(ui, data, out),
            GroupEditPage::Stats => stats_page(ui, data, out),
            GroupEditPage::Reactions => reactions_page(ui, data, state, out),
            GroupEditPage::Root => {}
        },
    );
}

/// 页头「保存」把当前页草稿转成动作（保持一致）。
pub(super) fn save_current_page(
    state: &GroupEditState,
    page: GroupEditPage,
    out: &mut GroupEditOutcome,
) {
    match page {
        GroupEditPage::Type => out.push(GroupEditAction::SaveType {
            public: state.is_public,
            username: state.username.trim().to_owned(),
        }),
        GroupEditPage::Permissions => out.push(GroupEditAction::SavePermissions(Box::new(
            state.permissions.clone(),
        ))),
        GroupEditPage::Topics => out.push(GroupEditAction::SaveTopics {
            enabled: state.topics_enabled,
            layout: TopicsLayout::from_index(state.topics_layout),
        }),
        GroupEditPage::DirectMessages => out.push(GroupEditAction::SaveDirectMessages {
            enabled: state.dm_enabled,
            star_count: state.dm_stars,
        }),
        GroupEditPage::Reactions => out.push(GroupEditAction::SaveReactions {
            mode: state.reactions_mode,
            emoji: state.selected_reactions.clone(),
        }),
        GroupEditPage::Appearance => out.push(GroupEditAction::SaveAppearance {
            name_color: state.name_color,
            profile_color: state.profile_color,
            emoji_status_id: None,
        }),
        _ => {}
    }
}

/// 主编辑页「聊天设置」区块是否出现。
pub fn shows_settings_section(data: &GroupEditData) -> bool {
    shows_type_row(data)
        || shows_discussion_row(data)
        || shows_appearance(data)
        || shows_auto_translate(data)
        || shows_direct_messages(data)
        || shows_linked_channel_row(data)
        || shows_topics(data)
        || shows_history_row(data)
        || shows_invite_links(data)
}

/// 群组类型行：只有创建者。
pub fn shows_type_row(data: &GroupEditData) -> bool {
    data.is_creator
}

/// 讨论行：频道创建者配置讨论组。
pub fn shows_discussion_row(data: &GroupEditData) -> bool {
    data.is_creator && data.kind.is_channel()
}

/// 外观行：只有创建者。
pub fn shows_appearance(data: &GroupEditData) -> bool {
    data.is_creator
}

/// 自动翻译：频道 + 可改信息。
pub fn shows_auto_translate(data: &GroupEditData) -> bool {
    data.kind.is_channel() && data.can_change_info
}

/// 私信行：频道创建者。
pub fn shows_direct_messages(data: &GroupEditData) -> bool {
    data.is_creator && data.kind.is_channel()
}

/// 已关联频道行：非频道且存在关联聊天。
pub fn shows_linked_channel_row(data: &GroupEditData) -> bool {
    !data.kind.is_channel() && data.linked_chat_id != 0
}

/// 历史可见性行。
pub fn shows_history_row(data: &GroupEditData) -> bool {
    if data.kind.is_channel() {
        return false;
    }
    if data.kind.is_basic_group() {
        return data.is_creator;
    }
    if !data.can_change_info {
        return false;
    }
    if data.has_username {
        return false;
    }
    data.linked_chat_id == 0
}

/// 邀请链接行：可邀请用户且没有公开用户名。
pub fn shows_invite_links(data: &GroupEditData) -> bool {
    data.can_invite_users && !data.has_username
}

/// 权限行。
pub fn shows_permissions(data: &GroupEditData) -> bool {
    if data.kind.is_channel() {
        return false;
    }
    if data.kind.is_basic_group() {
        return data.is_creator;
    }
    data.can_restrict_members
}

/// 黑名单行。
pub fn shows_blacklist(data: &GroupEditData) -> bool {
    data.kind.is_true_supergroup() && data.can_restrict_members
}

/// 近期操作。
pub fn shows_event_log(data: &GroupEditData) -> bool {
    data.kind.is_true_supergroup()
}

/// 助推 / 统计。
pub fn shows_boost(data: &GroupEditData) -> bool {
    data.kind.is_supergroup()
}

pub fn shows_stats(data: &GroupEditData) -> bool {
    data.kind.is_supergroup()
}

/// 话题行。
pub fn shows_topics(data: &GroupEditData) -> bool {
    data.is_creator && !data.kind.is_channel() && data.linked_chat_id == 0
}

/// 删除 / 退出按钮：v-if="isCreator || canLeave"，canLeave = !isCreator，恒显示。
pub fn shows_leave_or_delete(_data: &GroupEditData) -> bool {
    true
}

/// 删除 / 退出按钮文案。
pub fn leave_or_delete_label(data: &GroupEditData) -> String {
    if data.is_creator {
        if data.kind.is_channel() {
            crate::i18n::tr_owned("ChannelDelete")
        } else {
            crate::i18n::tr_owned("DeleteThisGroup")
        }
    } else if data.kind.is_channel() {
        crate::i18n::tr_owned("LeaveChannelMenu")
    } else {
        crate::i18n::tr_owned("LeaveMegaMenu")
    }
}

/// 自动翻译被 Boost 等级锁住。
pub fn auto_translate_locked(data: &GroupEditData) -> bool {
    data.boost_level < data.min_auto_translate_level
}

/// 群组类型摘要。
pub fn type_summary(data: &GroupEditData) -> String {
    let (base, protected) = if data.kind.is_channel() {
        (
            if data.has_username {
                crate::i18n::tr("ChannelPublic", "SavedOpenChannel")
            } else {
                crate::i18n::tr("ChannelPrivate", "ChannelPrivate")
            },
            crate::i18n::tr("RestrictSavingContent", "RestrictSavingContent"),
        )
    } else {
        (
            if data.has_username {
                crate::i18n::tr_owned("MegaPublic")
            } else {
                crate::i18n::tr_owned("MegaPrivate")
            },
            crate::i18n::tr("RestrictSavingContent", "RestrictSavingContent"),
        )
    };
    if data.has_protected_content {
        format!("{base} · {protected}")
    } else {
        base
    }
}

// ── 页面入口 ────────────────────────────────────────────────
