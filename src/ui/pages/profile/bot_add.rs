//! 机器人「添加到群组或频道」：选择对话弹窗 + 管理员权限设置弹窗。
//!
//! 交互：三段候选（我管理的频道 → 我管理的群组 → 群组，带搜索）+ 管理员权限设置
//! 弹窗（频道里的机器人只能是管理员；群组可切「以普通成员身份加入」）。
//! 文案 key：AddToGroupOrChannel / ChooseGroup / ChooseChannel / Add / Cancel；
//! 权限项复用群编辑页管理员弹窗的同一批 key（EditAdmin*）。
//!
//! 本模块只画 UI 与产出动作：候选对话过滤、TDLib 请求与第二层权限判定全部在
//! app::bot_add（V1：权限判定只有一处实现）。

use eframe::egui::{self, Ui};

use crate::store::models::AvatarPhoto;
use crate::ui::components::icons::Icon;
use crate::ui::components::settings_kit::{self, ModalChoice};
use crate::ui::components::widgets::{self, RowLeading};
use crate::ui::pages::profile_edit::switch_text_row;
use crate::ui::pages::profile_edit::AdminRights;

use super::state::{ProfileOutcome, ProfileUiAction, ProfileUiState};

/// 选择器的候选项（只保留渲染与判定所需字段；App 从 chats + membership 生成）。
#[derive(Debug, Clone, PartialEq)]
pub struct BotTargetChat {
    pub chat_id: i64,
    pub title: String,
    pub accent: u8,
    pub photo: Option<AvatarPhoto>,
    /// 频道（机器人加入频道只能作为管理员）。
    pub is_channel: bool,
    /// 我在该对话里有「添加管理员」权限（rights.can_promote_members 或群主）。
    pub can_promote: bool,
    /// 论坛群（只有论坛才有「管理话题」权限位）。
    pub is_forum: bool,
}

/// 弹窗当前步骤。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotAddStage {
    /// 选择对话。
    #[default]
    Choose,
    /// 管理员权限设置。
    Rights,
}

/// 机器人「添加到群组或频道」弹窗状态（App 持有，按账户清理）。
#[derive(Debug, Clone)]
pub struct BotAddState {
    pub bot_user_id: i64,
    pub bot_name: String,
    /// 选择阶段的搜索词（关闭弹窗时清空）。
    pub query: String,
    /// 已选对话 id（跨阶段保留：权限弹窗靠它定位目标）。
    pub selected: Option<i64>,
    pub stage: BotAddStage,
    /// 是否以管理员身份加入（频道恒为 true；群组可以关掉改成普通成员）。
    pub as_admin: bool,
    /// 权限草稿（管理员身份的开关集合）。
    pub rights: AdminRights,
}

impl Default for BotAddState {
    fn default() -> Self {
        Self {
            bot_user_id: 0,
            bot_name: String::new(),
            query: String::new(),
            selected: None,
            stage: BotAddStage::Choose,
            // 进来先按管理员走，群组里的开关可以关掉改成普通成员（频道没有这个开关）。
            as_admin: true,
            rights: AdminRights::default(),
        }
    }
}

/// 弹窗只读数据快照。
pub struct BotAddData<'a> {
    pub bot_user_id: i64,
    pub bot_name: &'a str,
    /// 机器人头像与强调色（资料页当前用户资料快照）。
    pub bot_accent: u8,
    pub bot_photo: Option<&'a AvatarPhoto>,
    /// userTypeBot.can_join_groups：false 时只提供频道（标题也换成 Choose a Channel）。
    pub can_join_groups: bool,
    /// App 过滤后的候选对话。
    pub targets: &'a [BotTargetChat],
}

/// 点「Add」之后的去向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotAddStep {
    /// 先进管理员权限弹窗（频道恒为管理员；群组里我能加管理员）。
    Rights,
    /// 直接以普通成员加入（群组 + 没有添加管理员的权限）。
    AddAsMember,
}

/// 单步判定：频道恒为管理员；群组里有「添加管理员」权限才进权限设置。
pub fn bot_add_step(target: &BotTargetChat) -> BotAddStep {
    if target.is_channel || target.can_promote {
        BotAddStep::Rights
    } else {
        BotAddStep::AddAsMember
    }
}

/// 关闭弹窗并清掉本次会话的临时状态（阶段 / 搜索词 / 选中项一起复位）。
fn close(state: &mut ProfileUiState) {
    state.bot_add = BotAddState::default();
    state.close_dialog();
}

pub(super) fn bot_add_dialog(
    ctx: &egui::Context,
    data: &BotAddData<'_>,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
) {
    // H11：临时状态借出（mem::take），渲染完再放回；不整份 clone UI 状态。
    let mut bot = std::mem::take(&mut state.bot_add);
    let mut closed = false;
    match bot.stage {
        BotAddStage::Choose => choose_dialog(ctx, data, &mut bot, out, &mut closed),
        BotAddStage::Rights => rights_dialog(ctx, data, &mut bot, out, &mut closed),
    }
    if closed {
        close(state);
    } else {
        state.bot_add = bot;
    }
}

/// 选择阶段：三段候选 + 搜索 + 行内头像 / 标题 / 选中勾，底栏 Cancel + Add。
fn choose_dialog(
    ctx: &egui::Context,
    data: &BotAddData<'_>,
    bot: &mut BotAddState,
    out: &mut ProfileOutcome,
    closed: &mut bool,
) {
    let title = if data.can_join_groups {
        crate::i18n::tr("ChooseGroup", "选择群组")
    } else {
        crate::i18n::tr("ChooseChannel", "选择频道")
    };
    let cancel = crate::i18n::tr("Cancel", "取消");
    let add = crate::i18n::tr("Add", "添加");
    // 选中项放 Cell：内容区改它、底栏按钮读它，两边都是共享借用（弹窗内容 / 底栏是两个
    // 闭包，同时可变借用同一个局部会编译不过）。
    let selected = std::cell::Cell::new(bot.selected);
    let mut query = std::mem::take(&mut bot.query);
    let result = settings_kit::modal_dialog(
        ctx,
        "profile-bot-add",
        &title,
        448.0,
        |ui: &mut Ui| {
            ui.add(
                egui::TextEdit::singleline(&mut query)
                    // 每个机器人一份搜索框状态：换机器人时不会带着上一个的输入光标。
                    .id(egui::Id::unique((
                        "profile-bot-add-search",
                        data.bot_user_id,
                    )))
                    .hint_text(crate::i18n::tr("Search", "搜索"))
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(8.0);
            let sections = visible_sections(data, &query);
            // 搜索后看不见的已选项要清掉，否则底部按钮作用在一个看不见的对话上。
            let still_visible = sections
                .iter()
                .any(|(_, rows)| rows.iter().any(|t| Some(t.chat_id) == selected.get()));
            if !still_visible {
                selected.set(None);
            }
            let any = sections.iter().any(|(_, rows)| !rows.is_empty());
            if !any {
                let text = empty_text(data, &query);
                settings_kit::empty_hint(ui, Icon::Search, &text);
                return;
            }
            crate::ui::components::touch_scroll::prepare(ui, "profile_bot_add_scroll");
            crate::ui::components::touch_scroll::vertical("profile_bot_add_scroll")
                .max_height(320.0)
                .show(ui, |ui| {
                    for (section_title, rows) in &sections {
                        if rows.is_empty() {
                            continue;
                        }
                        settings_kit::caption(ui, section_title);
                        for target in rows {
                            let response = widgets::avatar_row(
                                ui,
                                &format!("bot-add:{}", target.chat_id),
                                RowLeading::Avatar {
                                    title: &target.title,
                                    accent: target.accent,
                                    photo: target.photo.as_ref(),
                                },
                                &target.title,
                                selected.get() == Some(target.chat_id),
                            );
                            if response.clicked() {
                                selected.set(Some(target.chat_id));
                            }
                        }
                    }
                });
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            let mut choice = ModalChoice::None;
            if settings_kit::button(ui, &cancel, false) {
                choice = ModalChoice::Close;
            }
            if settings_kit::button_enabled(ui, &add, true, selected.get().is_some()) {
                choice = ModalChoice::Primary;
            }
            choice
        }),
    );
    bot.query = query;
    bot.selected = selected.get();
    if result.primary {
        let Some(target) = bot
            .selected
            .and_then(|id| data.targets.iter().find(|t| t.chat_id == id))
        else {
            *closed = true;
            return;
        };
        match bot_add_step(target) {
            BotAddStep::Rights => {
                bot.stage = BotAddStage::Rights;
                bot.as_admin = true;
            }
            BotAddStep::AddAsMember => {
                // 普通成员加入：不再进权限弹窗；发送后由 App 关弹窗 / 报错。
                out.push(ProfileUiAction::AddBotAsMember {
                    chat_id: target.chat_id,
                    chat_title: target.title.clone(),
                });
            }
        }
        return;
    }
    if result.closed {
        *closed = true;
    }
}

/// 权限阶段：标题 AddToGroupOrChannel；群组多一个「以管理员身份添加」开关，
/// 关掉后隐藏权限列表、按钮改成「以成员身份添加机器人」。
fn rights_dialog(
    ctx: &egui::Context,
    data: &BotAddData<'_>,
    bot: &mut BotAddState,
    out: &mut ProfileOutcome,
    closed: &mut bool,
) {
    let Some(target) = bot
        .selected
        .and_then(|id| data.targets.iter().find(|t| t.chat_id == id))
    else {
        // 目标对话已不在候选里（账号切换 / 权限变化）：直接收起，不留空弹窗。
        *closed = true;
        return;
    };
    let channel = target.is_channel;
    let forum = target.is_forum;
    let title = crate::i18n::tr("AddToGroupOrChannel", "添加到群组或频道");
    let cancel = crate::i18n::tr("Cancel", "取消");
    let admin_label = crate::i18n::tr_own("以管理员身份添加机器人");
    let member_label = crate::i18n::tr_own("以成员身份添加机器人");
    let as_admin_label = crate::i18n::tr_own("以管理员身份添加");
    let as_admin = std::cell::Cell::new(bot.as_admin);
    let mut rights = bot.rights;
    let result = settings_kit::modal_dialog(
        ctx,
        "profile-bot-add-rights",
        &title,
        448.0,
        |ui: &mut Ui| {
            // 机器人身份行：40 圆形头像 + 名字。
            let (identity, _) = ui.allocate_exact_size(
                eframe::egui::Vec2::new(ui.available_width(), 48.0),
                eframe::egui::Sense::hover(),
            );
            let avatar = eframe::egui::Rect::from_center_size(
                eframe::egui::Pos2::new(identity.left() + 20.0, identity.center().y),
                eframe::egui::Vec2::splat(40.0),
            );
            crate::ui::components::avatars::paint(
                ui,
                avatar,
                data.bot_name,
                data.bot_accent,
                data.bot_photo,
                100,
                false,
                crate::tdlib::queue::Priority::High,
            );
            ui.put(
                eframe::egui::Rect::from_min_size(
                    eframe::egui::Pos2::new(avatar.right() + 12.0, identity.center().y - 10.0),
                    eframe::egui::Vec2::new(
                        (identity.right() - avatar.right() - 12.0).max(40.0),
                        20.0,
                    ),
                ),
                eframe::egui::Label::new(
                    eframe::egui::RichText::new(data.bot_name)
                        .size(14.0)
                        .color(crate::theme::text_primary()),
                )
                .truncate(),
            );
            ui.add_space(8.0);
            if !channel {
                let mut on = as_admin.get();
                if switch_text_row(ui, &as_admin_label, None, false, &mut on) {
                    as_admin.set(on);
                }
                ui.add_space(4.0);
            }
            if !as_admin.get() {
                return;
            }
            if channel {
                right_row(
                    ui,
                    &crate::i18n::tr("EditAdminChangeChannelInfo", "修改频道信息"),
                    &mut rights.can_change_info,
                );
                right_row(
                    ui,
                    &crate::i18n::tr("EditAdminPostMessages", "发布消息"),
                    &mut rights.can_post_messages,
                );
                right_row(
                    ui,
                    &crate::i18n::tr("EditAdminEditMessages", "编辑消息"),
                    &mut rights.can_edit_messages,
                );
                right_row(
                    ui,
                    &crate::i18n::tr("EditAdminDeleteMessages", "删除消息"),
                    &mut rights.can_delete_messages,
                );
            } else {
                right_row(
                    ui,
                    &crate::i18n::tr("EditAdminChangeGroupInfo", "修改群组信息"),
                    &mut rights.can_change_info,
                );
                right_row(
                    ui,
                    &crate::i18n::tr("EditAdminGroupDeleteMessages", "删除消息"),
                    &mut rights.can_delete_messages,
                );
            }
            right_row(
                ui,
                &crate::i18n::tr("EditAdminBanUsers", "封禁用户"),
                &mut rights.can_restrict_members,
            );
            right_row(
                ui,
                &crate::i18n::tr("EditAdminAddUsers", "邀请用户"),
                &mut rights.can_invite_users,
            );
            if !channel {
                right_row(
                    ui,
                    &crate::i18n::tr("EditAdminPinMessages", "置顶消息"),
                    &mut rights.can_pin_messages,
                );
                if forum {
                    // 语言包没有话题管理位的独立 key，自有 key（与群编辑页一致）。
                    right_row(
                        ui,
                        &crate::i18n::web("groupEdit.rightManageTopics", "管理话题"),
                        &mut rights.can_manage_topics,
                    );
                }
            }
            right_row(
                ui,
                &crate::i18n::web("groupEdit.rightVideoChats", "管理视频聊天"),
                &mut rights.can_manage_video_chats,
            );
            right_row(
                ui,
                &crate::i18n::tr("EditAdminAddAdmins", "添加管理员"),
                &mut rights.can_promote_members,
            );
            if channel {
                right_row(
                    ui,
                    &crate::i18n::tr("EditAdminManageDirect", "管理私信"),
                    &mut rights.can_manage_direct_messages,
                );
            } else {
                // 语言包没有匿名管理位的独立 key，自有 key（与群编辑页一致）。
                right_row(
                    ui,
                    &crate::i18n::web("groupEdit.rightAnonymous", "匿名管理"),
                    &mut rights.is_anonymous,
                );
            }
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            let mut choice = ModalChoice::None;
            if settings_kit::button(ui, &cancel, false) {
                choice = ModalChoice::Close;
            }
            // 关掉「以管理员身份添加」时按钮换成「以成员身份添加机器人」。
            let save = if !channel && !as_admin.get() {
                &member_label
            } else {
                &admin_label
            };
            if settings_kit::button(ui, save, true) {
                choice = ModalChoice::Primary;
            }
            choice
        }),
    );
    bot.as_admin = as_admin.get();
    bot.rights = rights;
    if result.primary {
        out.push(ProfileUiAction::SaveBotAdminRights {
            chat_id: target.chat_id,
            chat_title: target.title.clone(),
            rights: bot.rights,
            as_admin: bot.as_admin,
        });
        return;
    }
    if result.closed {
        *closed = true;
    }
}

/// 文字开关行（复用群编辑页的 switch_text_row，不另画一套开关）。
fn right_row(ui: &mut Ui, label: &str, value: &mut bool) {
    let mut on = *value;
    if switch_text_row(ui, label, None, false, &mut on) {
        *value = on;
    }
}

/// 三段候选：我管理的频道 → 我管理的群组 → 群组。
fn visible_sections<'a>(
    data: &BotAddData<'a>,
    query: &str,
) -> Vec<(String, Vec<&'a BotTargetChat>)> {
    let needle = query.trim().to_lowercase();
    let hit = |target: &&BotTargetChat| {
        needle.is_empty() || target.title.to_lowercase().contains(&needle)
    };
    let channels: Vec<&BotTargetChat> = data
        .targets
        .iter()
        .filter(|t| t.is_channel)
        .filter(hit)
        .collect();
    let managed: Vec<&BotTargetChat> = data
        .targets
        .iter()
        .filter(|t| !t.is_channel && t.can_promote)
        .filter(hit)
        .collect();
    let groups: Vec<&BotTargetChat> = data
        .targets
        .iter()
        .filter(|t| !t.is_channel && !t.can_promote)
        .filter(hit)
        .collect();
    // 语言包没有「我管理的频道 / 我管理的群组」这种分组标题，用自有文案。
    vec![
        (crate::i18n::tr_own("我管理的频道"), channels),
        (crate::i18n::tr_own("我管理的群组"), managed),
        (crate::i18n::tr_own("群组"), groups),
    ]
}

/// 空候选 / 搜索无结果的文案（带上机器人名字，用户才知道是哪个 bot 没有目标）。
fn empty_text(data: &BotAddData<'_>, query: &str) -> String {
    let searching = !query.trim().is_empty();
    let bot = data.bot_name.trim();
    if bot.is_empty() {
        return match (data.can_join_groups, searching) {
            (true, false) => crate::i18n::tr_own("没有可添加的群组或频道"),
            (true, true) => crate::i18n::tr_own("没有匹配的群组或频道"),
            (false, false) => crate::i18n::tr_own("没有可添加的频道"),
            (false, true) => crate::i18n::tr_own("没有匹配的频道"),
        };
    }
    // 语言包没有这句，自有文案。
    match (data.can_join_groups, searching) {
        (true, false) => format!("「{bot}」还没有可添加的群组或频道"),
        (true, true) => format!("没有匹配「{bot}」的群组或频道"),
        (false, false) => format!("「{bot}」还没有可添加的频道"),
        (false, true) => format!("没有匹配「{bot}」的频道"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(is_channel: bool, can_promote: bool) -> BotTargetChat {
        BotTargetChat {
            chat_id: 100,
            title: "群".into(),
            accent: 1,
            photo: None,
            is_channel,
            can_promote,
            is_forum: false,
        }
    }

    /// 频道恒为管理员：即使我没有添加管理员的权限也不做普通成员分支
    /// （频道里的机器人只能是管理员，候选过滤阶段已经把这种频道挡住了）。
    #[test]
    fn channel_always_opens_admin_rights() {
        assert_eq!(bot_add_step(&target(true, true)), BotAddStep::Rights);
        assert_eq!(bot_add_step(&target(true, false)), BotAddStep::Rights);
    }

    /// 群组：能加管理员 → 权限弹窗；不能 → 直接以普通成员加入。
    #[test]
    fn group_without_promote_adds_as_member() {
        assert_eq!(bot_add_step(&target(false, true)), BotAddStep::Rights);
        assert_eq!(bot_add_step(&target(false, false)), BotAddStep::AddAsMember);
    }

    /// 默认状态：管理员开关先开、阶段是选择。
    #[test]
    fn default_state_starts_as_admin_on_choose_stage() {
        let state = BotAddState::default();
        assert!(state.as_admin);
        assert_eq!(state.stage, BotAddStage::Choose);
        assert_eq!(state.selected, None);
    }

    /// 三段分组：频道 / 我管理的群组 / 群组各自归位，搜索只保留命中项。
    #[test]
    fn sections_split_channels_managed_and_plain_groups() {
        let targets = vec![
            target(true, true),
            target(false, true),
            target(false, false),
        ];
        let data = BotAddData {
            bot_user_id: 7,
            bot_name: "bot",
            bot_accent: 0,
            bot_photo: None,
            can_join_groups: true,
            targets: &targets,
        };
        let sections = visible_sections(&data, "");
        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].1.len(), 1); // 频道
        assert_eq!(sections[1].1.len(), 1); // 我管理的群组
        assert_eq!(sections[2].1.len(), 1); // 群组
        let filtered = visible_sections(&data, "不存在的名字");
        assert!(filtered.iter().all(|(_, rows)| rows.is_empty()));
    }

    /// 空态文案：能不能加群组 / 是否在搜索，四种组合各一句。
    #[test]
    fn empty_text_depends_on_can_join_groups_and_query() {
        let targets: Vec<BotTargetChat> = Vec::new();
        let data = BotAddData {
            bot_user_id: 7,
            bot_name: "bot",
            bot_accent: 0,
            bot_photo: None,
            can_join_groups: true,
            targets: &targets,
        };
        assert_eq!(empty_text(&data, ""), "「bot」还没有可添加的群组或频道");
        assert_eq!(empty_text(&data, "x"), "没有匹配「bot」的群组或频道");
        let channels_only = BotAddData {
            bot_user_id: 7,
            bot_name: "bot",
            bot_accent: 0,
            bot_photo: None,
            can_join_groups: false,
            targets: &targets,
        };
        assert_eq!(empty_text(&channels_only, ""), "「bot」还没有可添加的频道");
        assert_eq!(empty_text(&channels_only, "x"), "没有匹配「bot」的频道");
        // 没拿到机器人名字（截图钩子 / 资料还没回填）时退回不带名字的文案。
        let unnamed = BotAddData {
            bot_user_id: 0,
            bot_name: "",
            bot_accent: 0,
            bot_photo: None,
            can_join_groups: true,
            targets: &targets,
        };
        assert_eq!(empty_text(&unnamed, ""), "没有可添加的群组或频道");
    }
}
