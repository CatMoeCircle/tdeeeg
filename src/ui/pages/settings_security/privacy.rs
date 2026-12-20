//! 隐私和安全页：隐私项定义、隐私项弹窗与页面。

use super::dialogs::{account_ttl_modal, auto_delete_modal, blocked_modal, two_step_modal};
use super::widgets::{
    choice_row, input_row, label_refs, list_row, modal_dialog_buttons, modal_section, paragraph,
    preset_labels, privacy_row, section_end, text_action, ttl_duration, warning_banner, ModalSpec,
    RED,
};
use crate::settings::security::PRIVACY_ITEM_COUNT;
use crate::settings::{AutoDelete, Settings, Visibility};
use crate::theme;
use crate::ui::components::icons::Icon;
use crate::ui::components::settings_kit::{self as kit, PageOutcome, SettingsCommand};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsPage;
use eframe::egui::{Pos2, Sense, Ui, Vec2};

// ══════════════════════════════════════════════════════════════
// 2) 隐私和安全
// ══════════════════════════════════════════════════════════════

/// 隐私项。
///
/// 每项返回 (行标题, 行标题 key, 弹窗「谁可以…」标题, 标题 key)：key 是语言包
/// key，中文原文留作语言包缺省兜底。
/// key，中文原文留作语言包缺省兜底。
/// 「通话」用 `Calls`/`WhoCanCallMe`，「礼物」用 `PrivacyGifts`/`PrivacyGiftsTitle`。
fn privacy_def(
    i: usize,
) -> (
    &'static str,
    Option<&'static str>,
    &'static str,
    Option<&'static str>,
) {
    match i {
        0 => (
            "ActionBotDocumentPhone",
            Some("PrivacyPhone"),
            "PrivacyPhoneTitle",
            Some("PrivacyPhoneTitle"),
        ),
        1 => (
            "PrivacyLastSeen",
            Some("PrivacyLastSeen"),
            "LastSeenTitle",
            Some("LastSeenTitle"),
        ),
        2 => (
            "AccDescrProfilePicture",
            Some("PrivacyProfilePhoto"),
            "PrivacyProfilePhotoTitle",
            Some("PrivacyProfilePhotoTitle"),
        ),
        3 => (
            "BioLimitTitle",
            Some("PrivacyBio"),
            "PrivacyBioTitle",
            Some("PrivacyBioTitle"),
        ),
        4 => (
            "PrivacyBirthday",
            Some("PrivacyBirthday"),
            "PrivacyBirthdayTitle",
            Some("PrivacyBirthdayTitle"),
        ),
        5 => (
            "PrivacyMusic",
            Some("PrivacyMusic"),
            "PrivacyMusicTitle",
            Some("PrivacyMusicTitle"),
        ),
        6 => (
            "PrivacyForwards",
            Some("PrivacyForwards"),
            "PrivacyForwardsTitle",
            Some("PrivacyForwardsTitle"),
        ),
        7 => (
            "CallsDataUsage",
            Some("Calls"),
            "WhoCanCallMe",
            Some("WhoCanCallMe"),
        ),
        8 => (
            "Gift2Gift",
            Some("PrivacyGifts"),
            "PrivacyGiftsTitle",
            Some("PrivacyGiftsTitle"),
        ),
        9 => (
            "AttachAudio",
            Some("PrivacyVoiceMessages"),
            "PrivacyVoiceMessagesTitle",
            Some("PrivacyVoiceMessagesTitle"),
        ),
        10 => (
            "StarsTransactionFloodskipNumberName",
            Some("PrivacyMessages"),
            "PrivacyMessagesTitle",
            Some("PrivacyMessagesTitle"),
        ),
        _ => (
            "Invite",
            Some("PrivacyInvites"),
            "WhoCanAddMe",
            Some("WhoCanAddMe"),
        ),
    }
}

/// 有语言包 key 时按当前语言包取文案，否则用自有中文。
fn tr_pair(own: &str, key: Option<&'static str>) -> String {
    match key {
        Some(key) => crate::i18n::tr(key, own),
        None => own.to_owned(),
    }
}

fn privacy_premium(i: usize) -> bool {
    i == 9 || i == 10
}

fn privacy_vis(settings: &Settings, i: usize) -> Visibility {
    match i {
        0 => settings.privacy.phone_visibility,
        1 => settings.privacy.last_seen,
        2 => settings.privacy.profile_photo,
        3 => settings.security_extra.bio,
        4 => settings.security_extra.birthdate,
        5 => settings.security_extra.audio,
        6 => settings.privacy.forward,
        7 => settings.security_extra.calls,
        8 => settings.security_extra.gifts,
        9 => settings.security_extra.voice,
        10 => settings.security_extra.new_chat,
        11 => settings.privacy.group_invite,
        _ => Visibility::Everyone,
    }
}

/// 可见性标签
fn vis_label(vis: Visibility) -> String {
    match vis {
        Visibility::Everyone => crate::i18n::tr("LastSeenEverybody", "LastSeenEverybody"),
        Visibility::Contacts => crate::i18n::tr("LastSeenContacts", "StoryPrivacyOptionContacts"),
        Visibility::Nobody => crate::i18n::tr("LastSeenNobody", "没人"),
    }
}

fn privacy_summary(settings: &Settings, i: usize) -> String {
    let vis = privacy_vis(settings, i);
    if i == 10 {
        match vis {
            Visibility::Everyone => crate::i18n::tr("LastSeenEverybody", "LastSeenEverybody"),
            Visibility::Contacts => crate::i18n::tr(
                "PrivacyMessagesContactsAndPremium",
                "PrivacyMessagesContactsAndPremium",
            ),
            Visibility::Nobody => crate::i18n::tr("PrivateMessagesChargePrice", "PrivateMessagesChargePrice"),
        }
    } else {
        vis_label(vis)
    }
}

fn blocked_subtitle(settings: &Settings) -> String {
    let n = settings.privacy.blocked_users.len();
    if n > 0 {
        format!("{n}")
    } else {
        crate::i18n::tr("BlockedUsers", "没有被屏蔽的用户")
    }
}

fn two_step_subtitle(settings: &Settings) -> String {
    if settings.privacy.two_step {
        crate::i18n::tr("NotificationsOn", "NotificationsOn")
    } else {
        crate::i18n::tr("NotificationsOff", "Close")
    }
}

fn auto_delete_subtitle(settings: &Settings) -> String {
    if settings.security_extra.auto_delete_custom {
        format!(
            "{} {} {}",
            ttl_duration(settings.security_extra.custom_days),
            crate::i18n::tr_plural(
                "Hours",
                "{0} 小时",
                i64::from(settings.security_extra.custom_hours),
            ),
            crate::i18n::tr_plural(
                "Minutes",
                "{0} 分钟",
                i64::from(settings.security_extra.custom_minutes),
            )
        )
    } else if settings.privacy.auto_delete == AutoDelete::Off {
        crate::i18n::tr("ShortMessageLifetimeForever", "Close")
    } else {
        crate::i18n::tr_owned("own.legacy.all_messages_in_new_chats_will_be_deleted_automatically_after").replacen(
            "{}",
            &crate::i18n::tr_owned(settings.privacy.auto_delete.label()),
            1,
        )
    }
}

fn account_ttl_subtitle(days: u32) -> String {
    // 模板串先翻译模板、再填参数，否则渲染后的整句查不到表项（AGENTS §7.1）。
    crate::i18n::tr_owned("own.settings.if_you_don_t_log_in_for_the_account_will_be_deleted").replacen("{}", &ttl_duration(days), 1)
}

fn align_exception_names(ids: &[i64], names: &mut Vec<String>) {
    names.truncate(ids.len());
    for (position, user_id) in ids.iter().enumerate() {
        if names
            .get(position)
            .map_or(true, |name| name.trim().is_empty())
        {
            let label = user_id.to_string();
            if position < names.len() {
                names[position] = label;
            } else {
                names.push(label);
            }
        }
    }
}

/// 例外列表块（始终允许 / 始终禁止）。返回是否有本地变化或命令。
fn exceptions_editor(
    ui: &mut Ui,
    salt: &'static str,
    title: &str,
    hint: &str,
    input: &mut String,
    ids: &mut Vec<i64>,
    names: &mut Vec<String>,
    commands: &mut Vec<SettingsCommand>,
    index: usize,
    always: bool,
) -> bool {
    let mut changed = false;
    align_exception_names(ids, names);
    ui.add_space(4.0);
    modal_section(ui, title);
    if input_row(ui, input, hint, &crate::i18n::tr("Add", "TodoAddTasksButton")) {
        let query = input.trim().to_owned();
        if !query.is_empty() {
            input.clear();
            commands.push(SettingsCommand::AddPrivacyException {
                index,
                always,
                query,
            });
            changed = true;
        }
    }
    if ids.is_empty() {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
        widgets::text(
            ui,
            Pos2::new(rect.left() + 4.0, rect.center().y - 7.0),
            "own.settings-account.no_exceptions_yet",
            12.0,
            theme::text_faint(),
        );
    } else {
        let mut remove: Option<usize> = None;
        for (i, user_id) in ids.iter().copied().enumerate() {
            let name = names.get(i).cloned().unwrap_or_else(|| user_id.to_string());
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
            widgets::text(
                ui,
                Pos2::new(rect.left() + 4.0, rect.center().y - 8.0),
                &name,
                13.0,
                theme::text_primary(),
            );
            if text_action(
                ui,
                rect.right() - 4.0,
                rect.center().y,
                &crate::i18n::tr("Remove", "RemoveWallpaperAction"),
                RED,
                (salt, i),
            ) {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            let user_id = ids.remove(i);
            if i < names.len() {
                names.remove(i);
            }
            names.truncate(ids.len());
            commands.push(SettingsCommand::RemovePrivacyException {
                index,
                always,
                user_id,
            });
            changed = true;
        }
    }
    changed
}

/// 「添加例外」小节的说明文案
fn exceptions_help(i: usize) -> String {
    match i {
        0 => crate::i18n::tr(
            "PrivacyPhoneInfo2",
            "PrivacyForwardsInfo2",
        ),
        2 => crate::i18n::tr(
            "PrivacyProfilePhotoInfo2",
            "您可以将用户或群组添加为例外，以覆盖上面的设定。",
        ),
        3 => crate::i18n::tr(
            "PrivacyBioInfo3",
            "PrivacyBioInfo3",
        ),
        4 => crate::i18n::tr(
            "PrivacyBirthdayInfo3",
            "PrivacyBirthdayInfo3",
        ),
        5 => crate::i18n::tr(
            "PrivacyMusicInfo3",
            "PrivacyMusicInfo3",
        ),
        6 => crate::i18n::tr(
            "PrivacyForwardsInfo2",
            "PrivacyForwardsInfo2",
        ),
        7 => crate::i18n::tr("CustomCallInfo", "CustomCallInfo"),
        8 => crate::i18n::tr(
            "CustomShareGiftsInfo",
            "CustomShareGiftsInfo",
        ),
        9 => crate::i18n::tr(
            "PrivacyVoiceMessagesInfo2",
            "PrivacyVoiceMessagesInfo2",
        ),
        11 => crate::i18n::tr(
            "CustomShareInfo",
            "CustomShareInfo",
        ),
        _ => crate::i18n::tr(
            "CustomShareSettingsHelp",
            "CustomShareSettingsHelp",
        ),
    }
}

/// 例外块的显示规则（各隐私页的 /）。
///
/// - 「所有人」：所有人都已放行，「总是允许 / 总是分享给」没有对象，只留「从不允许 / 从不共享给」；
/// - 「我的联系人」：两个块都显示；
/// - 「没人」：所有人都已挡下，「从不允许」没有对象，只留「总是允许」。
///
/// 列表里已经有条目时仍然显示（守卫）
/// 否则切档位后已有规则会被藏起来、用户无法再移除。
fn privacy_exception_blocks_visible(
    i: usize,
    vis: Visibility,
    has_always: bool,
    has_never: bool,
) -> (bool, bool) {
    if i == 10 {
        // 私聊消息：只有「付费消息」档才有「免收费用」例外，且没有排除块。
        return (vis == Visibility::Nobody, false);
    }
    (
        vis != Visibility::Everyone || has_always,
        vis != Visibility::Nobody || has_never,
    )
}

fn privacy_item_modal(
    ui: &Ui,
    settings: &mut Settings,
    i: usize,
) -> (bool, bool, Vec<SettingsCommand>) {
    let (label_own, label_key, who_own, who_key) = privacy_def(i);
    let label = tr_pair(label_own, label_key);
    let who = tr_pair(who_own, who_key);
    let premium = privacy_premium(i);
    // 草稿落位：弹窗打开后的第一帧按当前设置初始化，之后所有交互都写回草稿。
    if settings.security_extra.privacy_draft != Some(i) {
        let vis_now = privacy_vis(settings, i);
        let find_now = settings.security_extra.phone_find;
        let hide_now = settings.security_extra.hide_read_time;
        let extra = &mut settings.security_extra;
        extra.privacy_draft = Some(i);
        extra.privacy_draft_visibility = vis_now;
        extra.privacy_draft_phone_find = find_now;
        extra.privacy_draft_hide_read = hide_now;
    }
    let mut commands = Vec::new();
    let id = format!("privacy_item_{i}");
    let primary_label = crate::i18n::tr("Save", "Save");
    let secondary_label = crate::i18n::tr("Cancel", "Cancel");
    let outcome = modal_dialog_buttons(
        ui,
        ModalSpec {
            id: &id,
            title: &label,
            with_back: false,
            width: 512.0,
            pad: 20.0,
            min_body: 0.0,
            divider: true,
        },
        Some(&primary_label),
        Some(&secondary_label),
        |ui| {
            // 从草稿取出本帧的本地副本，交互后写回草稿（立即模式没有别的跨帧存储）。
            let mut vis = settings.security_extra.privacy_draft_visibility;
            let mut phone_find = settings.security_extra.privacy_draft_phone_find;
            let mut hide_read = settings.security_extra.privacy_draft_hide_read;
            if premium {
                warning_banner(
                    ui,
                    &crate::i18n::tr(
                        "OptionPremiumRequiredMessage",
                        "订阅 Telegram 高级版 以启用此选项。",
                    )
                    .replace("**", ""),
                );
                ui.add_space(12.0);
            }
            match i {
                0 => {
                    modal_section(ui, &who);
                    let mut idx = vis.index();
                    let who_labels = preset_labels(3);
                    let who_refs = label_refs(&who_labels);
                    if kit::pill_group(ui, "phone_who", &who_refs, &mut idx) {
                        vis = Visibility::from_index(idx);
                    }
                    ui.add_space(8.0);
                    let phone_info = if vis == Visibility::Nobody {
                        crate::i18n::tr("PrivacyPhoneInfo3", "PrivacyPhoneInfo3")
                    } else {
                        crate::i18n::tr(
                            "PrivacyPhoneInfo",
                            "PrivacyPhoneInfo",
                        )
                    };
                    paragraph(ui, &phone_info);
                    // 号码对所有人可见时「通过号码找到我」没有作用对象，只在「没人」档显示
                    if vis == Visibility::Nobody {
                        ui.add_space(12.0);
                        kit::divider(ui);
                        ui.add_space(12.0);
                        modal_section(
                            ui,
                            &crate::i18n::tr("PrivacyPhoneTitle2", "PrivacyPhoneTitle2"),
                        );
                        let mut find_idx = if phone_find == Visibility::Nobody {
                            0
                        } else {
                            phone_find.index()
                        };
                        let find_labels = preset_labels(2);
                        let find_refs = label_refs(&find_labels);
                        if kit::pill_group(ui, "phone_find", &find_refs, &mut find_idx) {
                            phone_find = Visibility::from_index(find_idx);
                        }
                    }
                    ui.add_space(12.0);
                    kit::divider(ui);
                }
                1 => {
                    modal_section(ui, &who);
                    let mut idx = vis.index();
                    let who_labels = preset_labels(3);
                    let who_refs = label_refs(&who_labels);
                    if kit::pill_group(ui, "status_who", &who_refs, &mut idx) {
                        vis = Visibility::from_index(idx);
                    }
                    ui.add_space(8.0);
                    paragraph(
                        ui,
                        &crate::i18n::tr("CustomHelp", "CustomHelp"),
                    );
                    ui.add_space(12.0);
                    kit::divider(ui);
                    ui.add_space(4.0);
                    let _ = kit::switch_row(
                        ui,
                        &crate::i18n::tr("HideReadTime", "HideReadTime"),
                        Some(crate::i18n::tr_owned("own.settings-account.people_can_t_see_when_you_ve_read_their_messages").as_str()),
                        &mut hide_read,
                    );
                    ui.add_space(8.0);
                    kit::divider(ui);
                }
                10 => {
                    modal_section(ui, &who);
                    if choice_row(
                        ui,
                        &crate::i18n::tr("LastSeenEverybody", "LastSeenEverybody"),
                        vis == Visibility::Everyone,
                    ) {
                        vis = Visibility::Everyone;
                    }
                    ui.add_space(8.0);
                    if choice_row(
                        ui,
                        &crate::i18n::tr(
                            "PrivacyMessagesContactsAndPremium",
                            "PrivacyMessagesContactsAndPremium",
                        ),
                        vis == Visibility::Contacts,
                    ) {
                        vis = Visibility::Contacts;
                    }
                    ui.add_space(8.0);
                    if choice_row(
                        ui,
                        &crate::i18n::tr("PrivateMessagesChargePrice", "PrivateMessagesChargePrice"),
                        vis == Visibility::Nobody,
                    ) {
                        vis = Visibility::Nobody;
                    }
                    // 私聊消息只有「付费消息」档才有「免收费用」例外，而且没有排除块
                    // （ConvertFee 两个 HeaderedControl）。
                    let (show_messages_exceptions, _) =
                        privacy_exception_blocks_visible(i, vis, false, false);
                    if show_messages_exceptions {
                        ui.add_space(12.0);
                        kit::divider(ui);
                        ui.add_space(12.0);
                        modal_section(
                            ui,
                            &crate::i18n::tr("PrivateMessagesExceptionsHeader", "NotificationsExceptions"),
                        );
                        paragraph(
                            ui,
                            &crate::i18n::tr(
                                "PrivateMessagesExceptionsInfo",
                                "添加无需付费即可向您发送消息的用户或整个群组。",
                            ),
                        );
                        ui.add_space(8.0);
                        let label = crate::i18n::tr("PrivateMessagesExceptions", "RemoveMessageFeeTitle");
                        let ex = &mut settings.security_extra.privacy_exceptions[i];
                        exceptions_editor(
                            ui,
                            "always",
                            &label,
                            "own.settings-account.enter_a_username_or_group_name_to_add",
                            &mut ex.always_input,
                            &mut ex.always_ids,
                            &mut ex.always,
                            &mut commands,
                            i,
                            true,
                        );
                    }
                }
                _ => {
                    modal_section(ui, &who);
                    let mut idx = vis.index();
                    let who_labels = preset_labels(3);
                    let who_refs = label_refs(&who_labels);
                    if kit::pill_group(ui, "std_who", &who_refs, &mut idx) {
                        vis = Visibility::from_index(idx);
                    }
                    ui.add_space(12.0);
                    kit::divider(ui);
                }
            }
            // 例外块（例外列表直接读写 Settings，取消不回滚——服务端请求已发出）。
            if i != 10 {
                modal_section(ui, &crate::i18n::tr("AddExceptions", "ChannelAddException"));
                ui.add_space(2.0);
                paragraph(ui, &exceptions_help(i));
                ui.add_space(8.0);
                let (has_always, has_never) = {
                    let ex = &settings.security_extra.privacy_exceptions[i];
                    (!ex.always_ids.is_empty(), !ex.never_ids.is_empty())
                };
                let (show_always, show_never) =
                    privacy_exception_blocks_visible(i, vis, has_always, has_never);
                let share_style = matches!(i, 1 | 3 | 4 | 5);
                let always_label = if share_style {
                    crate::i18n::tr("AlwaysShareWith", "AlwaysShareWith")
                } else {
                    crate::i18n::tr("AlwaysAllow", "AlwaysAllow")
                };
                let never_label = if share_style {
                    crate::i18n::tr("NeverShareWith", "NeverShareWith")
                } else {
                    crate::i18n::tr("NeverAllow", "NeverAllow")
                };
                if show_always {
                    let ex = &mut settings.security_extra.privacy_exceptions[i];
                    exceptions_editor(
                        ui,
                        "always",
                        &always_label,
                        "own.settings-account.enter_a_username_or_group_name_to_add",
                        &mut ex.always_input,
                        &mut ex.always_ids,
                        &mut ex.always,
                        &mut commands,
                        i,
                        true,
                    );
                }
                if show_never {
                    if show_always {
                        ui.add_space(4.0);
                    }
                    let ex = &mut settings.security_extra.privacy_exceptions[i];
                    exceptions_editor(
                        ui,
                        "never",
                        &never_label,
                        "own.settings-account.enter_a_username_or_group_name_to_add",
                        &mut ex.never_input,
                        &mut ex.never_ids,
                        &mut ex.never,
                        &mut commands,
                        i,
                        false,
                    );
                }
            }
            settings.security_extra.privacy_draft_visibility = vis;
            settings.security_extra.privacy_draft_phone_find = phone_find;
            settings.security_extra.privacy_draft_hide_read = hide_read;
            false
        },
    );
    let mut changed = false;
    let mut close = outcome.closed;
    if outcome.primary {
        let vis = settings.security_extra.privacy_draft_visibility;
        match i {
            0 => settings.privacy.phone_visibility = vis,
            1 => settings.privacy.last_seen = vis,
            2 => settings.privacy.profile_photo = vis,
            6 => settings.privacy.forward = vis,
            11 => settings.privacy.group_invite = vis,
            _ => {
                if let Some(slot) = match i {
                    3 => Some(&mut settings.security_extra.bio),
                    4 => Some(&mut settings.security_extra.birthdate),
                    5 => Some(&mut settings.security_extra.audio),
                    7 => Some(&mut settings.security_extra.calls),
                    8 => Some(&mut settings.security_extra.gifts),
                    9 => Some(&mut settings.security_extra.voice),
                    10 => Some(&mut settings.security_extra.new_chat),
                    _ => None,
                } {
                    *slot = vis;
                }
            }
        }
        commands.insert(
            0,
            SettingsCommand::SetPrivacyVisibility {
                index: i,
                visibility: vis,
            },
        );
        if i == 0 {
            let find = settings.security_extra.privacy_draft_phone_find;
            settings.security_extra.phone_find = find;
            commands.push(SettingsCommand::SetPhoneFinding(find));
        }
        if i == 1 {
            let hide = settings.security_extra.privacy_draft_hide_read;
            settings.security_extra.hide_read_time = hide;
            commands.push(SettingsCommand::SetHideReadDate(hide));
        }
        changed = true;
        close = true;
    } else {
        commands.clear();
    }
    if close {
        // 草稿只在弹窗打开期间有效；下次打开按服务端最新值重新落位。
        settings.security_extra.privacy_draft = None;
    }
    (close, changed, commands)
}

pub fn privacy_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;
    let mut open_page: Option<SettingsPage> = None;

    out.back = kit::page_scaffold(
        ui,
        &crate::i18n::tr("PrivacySettings", "PrivacySettings"),
        |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // ── A. 安全──
            kit::section_header(ui, "Page4Title");
            let blocked_text = blocked_subtitle(settings);
            let two_step_text = two_step_subtitle(settings);
            let auto_delete_text = auto_delete_subtitle(settings);
            let sessions_text = format!("{}", settings.devices.len());
            let login_email = settings.security_extra.login_email_pattern.clone();
            kit::card(ui, |ui| {
                if list_row(
                    ui,
                    Some(Icon::ShieldAlert),
                    &crate::i18n::tr("BlockedUsers", "BlockedUsers"),
                    &blocked_text,
                    true,
                    true,
                    62.0,
                ) {
                    settings.security_extra.blocked_open = true;
                }
                kit::divider(ui);
                if list_row(
                    ui,
                    Some(Icon::KeyRound),
                    &crate::i18n::tr("TwoStepVerification", "TwoStepVerification"),
                    &two_step_text,
                    true,
                    true,
                    62.0,
                ) {
                    settings.security_extra.two_step_open = true;
                    // 打开即按账号状态落位：没有密码直接新建密码；
                    // **已经有密码则先进认证门禁**，验证通过后才进管理菜单。
                    settings.security_extra.two_step_step = if settings.privacy.two_step {
                        super::dialogs::TWO_STEP_AUTH
                    } else {
                        super::dialogs::TWO_STEP_SETUP
                    };
                    settings.security_extra.two_step_error.clear();
                    settings.security_extra.two_step_current.clear();
                    settings.security_extra.two_step_verified.clear();
                    settings.security_extra.two_step_password.clear();
                    settings.security_extra.two_step_confirm.clear();
                    settings.security_extra.two_step_code.clear();
                }
                kit::divider(ui);
                if list_row(
                    ui,
                    Some(Icon::RotateCcw),
                    &crate::i18n::tr("AutoDeleteMessages", "AutoDeleteMessages"),
                    &auto_delete_text,
                    true,
                    true,
                    62.0,
                ) {
                    settings.security_extra.auto_delete_open = true;
                }
                if !login_email.is_empty() {
                    kit::divider(ui);
                    let _ = list_row(
                        ui,
                        Some(Icon::MailOpen),
                        &crate::i18n::tr("EmailLogin", "EmailLogin"),
                        &login_email,
                        false,
                        false,
                        62.0,
                    );
                }
                kit::divider(ui);
                if list_row(
                    ui,
                    Some(Icon::Smartphone),
                    &crate::i18n::tr("SessionsTitle", "Devices"),
                    &sessions_text,
                    true,
                    true,
                    62.0,
                ) {
                    open_page = Some(SettingsPage::Devices);
                }
            });
            section_end(ui);

            // ── B. 可见性和权限──
            kit::section_header(ui, &crate::i18n::tr("PrivacyTitle", "PrivacyTitle"));
            kit::card(ui, |ui| {
                for i in 0..PRIVACY_ITEM_COUNT {
                    if i > 0 {
                        kit::divider(ui);
                    }
                    let (label_own, label_key, _, _) = privacy_def(i);
                    let label = tr_pair(label_own, label_key);
                    let summary = privacy_summary(settings, i);
                    if privacy_row(ui, &label, &summary, privacy_premium(i)) {
                        settings.security_extra.expanded_privacy = Some(i);
                    }
                }
            });
            section_end(ui);

            // ── C. 账号删除时间──
            kit::section_header(ui, &crate::i18n::tr("DeleteMyAccount", "DeleteMyAccount"));
            let account_text = account_ttl_subtitle(settings.security_extra.account_ttl_days);
            kit::card(ui, |ui| {
                if list_row(
                    ui,
                    Some(Icon::Trash2),
                    "DeleteAccountIfAwayFor2",
                    &account_text,
                    true,
                    true,
                    70.0,
                ) {
                    settings.security_extra.account_ttl_open = true;
                }
            });
            section_end(ui);

            // ── D. 敏感内容──
            kit::section_header(ui, "SensitiveTitle");
            let available = settings.security_extra.sensitive_available;
            let available_desc =
                crate::i18n::tr("ShowSensitiveContentInfo", "ShowSensitiveContentInfo");
            let unavailable_desc = crate::i18n::tr_owned("own.common.this_account_cannot_change_this_setting");
            let sensitive_desc: &str = if available {
                &available_desc
            } else {
                &unavailable_desc
            };
            if available {
                if kit::switch_card(
                    ui,
                    &crate::i18n::tr("ShowSensitiveContent", "ShowSensitiveContent"),
                    sensitive_desc,
                    &mut settings.security_extra.ignore_sensitive,
                    Vec2::new(36.0, 20.0),
                ) {
                    out.commands.push(SettingsCommand::SetIgnoreSensitive(
                        settings.security_extra.ignore_sensitive,
                    ));
                    changed = true;
                }
            } else {
                kit::switch_card_readonly(
                    ui,
                    &crate::i18n::tr("ShowSensitiveContent", "ShowSensitiveContent"),
                    sensitive_desc,
                    settings.security_extra.ignore_sensitive,
                    Vec2::new(36.0, 20.0),
                );
            }
            ui.add_space(24.0);
            kit::divider(ui);
            ui.add_space(32.0);

            // ── E. 安全模式──
            // 机器人消息里的 HTML 小组件本端暂不渲染，因此不提供
            // 「HTML 组件安全模式 / 确认 HTML 组件」开关；其余安全选项由下方总开关统一控制。
            kit::section_header(ui, "安全模式");
            paragraph(
            ui,
            "仅作用于客户端。下方选项会在确认 Mini App、风险文件和陌生会话前询问；不会改变账号隐私设置，也不影响任何存在 Telegram 服务端的数据。",
        );
            ui.add_space(16.0);
            if kit::switch_card(
                ui,
                "安全模式",
                "打开后，下方几个选项才会生效。",
                &mut settings.security_extra.lockdown_enabled,
                Vec2::new(36.0, 20.0),
            ) {
                changed = true;
            }
            let lockdown_on = settings.security_extra.lockdown_enabled;
            ui.add_space(12.0);
            if lockdown_on {
                if kit::switch_card(
                    ui,
                    "own.common.confirm_non_contact_chats",
                    "own.common.ask_before_opening_a_private_chat_with_someone_outside_your_cont",
                    &mut settings.security_extra.lockdown_non_contacts,
                    Vec2::new(36.0, 20.0),
                ) {
                    changed = true;
                }
            } else {
                kit::switch_card_readonly(
                    ui,
                    "own.common.confirm_non_contact_chats",
                    "own.common.ask_before_opening_a_private_chat_with_someone_outside_your_cont",
                    settings.security_extra.lockdown_non_contacts,
                    Vec2::new(36.0, 20.0),
                );
            }
            ui.add_space(12.0);
            if lockdown_on {
                if kit::switch_card(
                    ui,
                    "own.common.confirm_mini_apps",
                    "own.common.ask_every_time_before_launching_a_mini_app",
                    &mut settings.security_extra.lockdown_mini_apps,
                    Vec2::new(36.0, 20.0),
                ) {
                    changed = true;
                }
            } else {
                kit::switch_card_readonly(
                    ui,
                    "own.common.confirm_mini_apps",
                    "own.common.ask_every_time_before_launching_a_mini_app",
                    settings.security_extra.lockdown_mini_apps,
                    Vec2::new(36.0, 20.0),
                );
            }
            ui.add_space(12.0);
            if lockdown_on {
                if kit::switch_card(
                    ui,
                    "own.common.warn_about_risky_files",
                    "own.common.warn_before_opening_risky_files_executables_can_only_be_revealed",
                    &mut settings.security_extra.lockdown_warn_files,
                    Vec2::new(36.0, 20.0),
                ) {
                    changed = true;
                }
            } else {
                kit::switch_card_readonly(
                    ui,
                    "own.common.warn_about_risky_files",
                    "own.common.warn_before_opening_risky_files_executables_can_only_be_revealed",
                    settings.security_extra.lockdown_warn_files,
                    Vec2::new(36.0, 20.0),
                );
            }
            ui.add_space(24.0);

            // ── 弹窗──
            if settings.security_extra.blocked_open {
                let (close, dirty, commands) = blocked_modal(ui, settings);
                if close {
                    settings.security_extra.blocked_open = false;
                }
                if dirty {
                    changed = true;
                }
                out.commands.extend(commands);
            }
            if settings.security_extra.two_step_open {
                let (close, saved, msg, commands) = two_step_modal(ui, settings);
                if close {
                    settings.security_extra.two_step_open = false;
                    // 关窗即清敏感态：密码 / 已验证密码 / 明文显示开关都不留在内存里。
                    settings.security_extra.two_step_current.clear();
                    settings.security_extra.two_step_verified.clear();
                    settings.security_extra.two_step_password.clear();
                    settings.security_extra.two_step_confirm.clear();
                    settings.security_extra.two_step_code.clear();
                    settings.security_extra.two_step_show = false;
                    settings.security_extra.two_step_error.clear();
                }
                if saved {
                    changed = true;
                }
                if msg.is_some() {
                    note = msg;
                }
                out.commands.extend(commands);
            }
            if settings.security_extra.auto_delete_open {
                let (close, saved, commands) = auto_delete_modal(ui, settings);
                if close {
                    settings.security_extra.auto_delete_open = false;
                }
                if saved {
                    changed = true;
                }
                out.commands.extend(commands);
            }
            if settings.security_extra.account_ttl_open {
                let (close, saved, commands) = account_ttl_modal(ui, settings);
                if close {
                    settings.security_extra.account_ttl_open = false;
                }
                if saved {
                    changed = true;
                }
                out.commands.extend(commands);
            }
            if let Some(i) = settings.security_extra.expanded_privacy {
                let (close, saved, commands) = privacy_item_modal(ui, settings, i);
                if close {
                    settings.security_extra.expanded_privacy = None;
                }
                if saved {
                    changed = true;
                }
                out.commands.extend(commands);
            }
        },
    );

    out.changed = changed;
    out.note = note;
    out.open = open_page;
    out
}
