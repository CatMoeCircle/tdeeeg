//! 资料页单测：菜单行、动作、信息卡行、标识图与自动删除文案。

use super::dialogs::{
    auto_delete_dialog_title, auto_delete_label, encryption_key_description, format_ttl,
    protected_content_target, secret_ttl_title, ttl_options, ttl_unit,
};
use super::hero::{actions_for, handle_action, hero_height, shows_secret_lock, ProfileAction};
use super::info_card::{copy_text, info_row_menu_entries, info_rows, InfoRowKind, InfoRowTrailing};
use super::menu::{
    more_menu_placement, more_menu_rows, more_menu_size, request_shared_menu, MoreMenuAction,
};
use super::page::profile_page_with_state;
use super::paint::{hex_rows, identicon_grid};
use super::state::{
    ProfileCopyJsonKind, ProfileMenuItem, ProfileOutcome, ProfileUiAction, ProfileUiState,
};
use crate::settings::Settings;
use crate::store::profile::{BotPanel, ProfileData, ProfileDialog, ProfileKind, ProfileTabKey};
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};

use crate::store::models::ContactItem;
use crate::store::profile::BusinessInfo;

#[test]
fn ttl_labels_follow_unigram_locale_format() {
    // 语言包条目（Assets/lang/unigram-en.json + run-data/langpack）的取值口径。
    assert_eq!(
        format_ttl(0),
        crate::i18n::tr("ShortMessageLifetimeForever", "关闭")
    );
    assert_eq!(format_ttl(86_400), ttl_unit("Days", "{0} 天", 1));
    assert_eq!(format_ttl(604_800), ttl_unit("Weeks", "{0} 周", 1));
    assert_eq!(format_ttl(2_678_400), ttl_unit("Months", "{0} 个月", 1));
    // 未按周对齐时是「N 周 M 天」。
    assert_eq!(
        format_ttl(15 * 86_400),
        format!(
            "{} {}",
            ttl_unit("Weeks", "{0} 周", 2),
            ttl_unit("Days", "{0} 天", 1)
        )
    );
    // 不带占位符残留：任何时长都不能把 {0} / {n} 漏到界面上。
    for seconds in [30, 3_600, 86_400, 604_800, 2_678_400, 31_536_000] {
        let text = format_ttl(seconds);
        assert!(!text.contains("{0}"), "{seconds} 秒漏了占位符: {text}");
        assert!(!text.contains("{n}"), "{seconds} 秒漏了占位符: {text}");
    }
}

#[test]
fn ttl_options_follow_unigram_chat_ttl_popup() {
    // 秘密聊天 21 档（0–15 秒逐档 + 30 秒 / 1 分钟 / 1 小时 / 1 天 / 1 周），
    // 资料页自动删除 17 档。
    let secret = ttl_options(ProfileKind::Secret);
    assert_eq!(secret.len(), 21, "秘密聊天档位数照 ChatTtlType.Secret");
    assert_eq!(secret.first(), Some(&0));
    assert_eq!(secret.last(), Some(&604_800));
    assert_eq!(
        &secret[..16],
        &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]
    );
    assert_eq!(&secret[16..], &[30, 60, 3_600, 86_400, 604_800]);

    let auto = ttl_options(ProfileKind::User);
    assert_eq!(auto.len(), 17, "普通会话档位数照 ChatTtlType.Auto");
    assert_eq!(auto.first(), Some(&0));
    assert_eq!(auto.last(), Some(&31_536_000));
    assert_eq!(
        &auto[..8],
        &[0, 86_400, 172_800, 259_200, 345_600, 432_000, 518_400, 604_800]
    );
    assert_eq!(
        &auto[8..],
        &[
            1_209_600, 1_814_400, 2_678_400, 5_356_800, 8_035_200, 10_713_600, 13_392_000,
            16_070_400, 31_536_000,
        ]
    );

    // 只有秘密聊天走 Secret；资料页其余会话（自己 / 用户 / 群 / 频道 / 机器人）
    // 一律 Auto —— ChatTtlType.Normal 是会话内入口的 3 档，不属于资料页。
    for kind in [
        ProfileKind::Own,
        ProfileKind::User,
        ProfileKind::Group,
        ProfileKind::Channel,
        ProfileKind::Bot,
    ] {
        assert_eq!(
            ttl_options(kind).len(),
            17,
            "{kind:?} 不属于秘密聊天，应走 Auto 档位"
        );
    }
    assert_ne!(
        ttl_options(ProfileKind::Secret),
        ttl_options(ProfileKind::User)
    );
}

#[test]
fn format_ttl_covers_secret_option_units() {
    // Locale.FormatTtl 同口径：5 / 30 秒走秒，60 秒走分钟，3600 秒走小时
    // 1 天走天，1 周走周（单数去掉复数 s，中文没有 s 不受影响）。
    assert_eq!(format_ttl(5), ttl_unit("Seconds", "{0} 秒", 5));
    assert_eq!(format_ttl(30), ttl_unit("Seconds", "{0} 秒", 30));
    assert_eq!(format_ttl(60), ttl_unit("Minutes", "{0} 分钟", 1));
    assert_eq!(format_ttl(3_600), ttl_unit("Hours", "{0} 小时", 1));
    assert_eq!(format_ttl(86_400), ttl_unit("Days", "{0} 天", 1));
    assert_eq!(format_ttl(604_800), ttl_unit("Weeks", "{0} 周", 1));
    // 秘密聊天的每一档都要出文案，且不许留下 {0} / {n} 占位符。
    for seconds in ttl_options(ProfileKind::Secret) {
        let text = format_ttl(*seconds);
        assert!(!text.is_empty(), "{seconds} 秒没有文案");
        assert!(!text.contains('{'), "{seconds} 秒漏了占位符: {text}");
    }
}

#[test]
fn encryption_key_description_uses_official_template_without_markdown() {
    let text = encryption_key_description("阿哲");
    // 名字替换掉 {0} / {1}，加粗标记不留在纯文本里。
    assert!(text.contains("阿哲"));
    assert!(!text.contains("**"));
    assert!(!text.contains("{0}"));
    assert!(!text.contains("{1}"));
    // 末尾「了解更多」由弹窗里的链接行承担，正文不再重复它。
    assert!(text.rfind("telegram.org").is_none());
}

pub(crate) fn test_profile() -> ProfileData {
    let mut data = crate::store::profile::for_contact(&ContactItem {
        id: 42,
        deleted: false,
        name: "测试用户".to_owned(),
        username: Some("tester".to_owned()),
        accent: 3,
        online: true,
        is_mutual_contact: false,
        status: "在线".to_owned(),
        photo: None,
    });
    data.chat_id = Some(42);
    data.bio = Some("第一行简介\n第二行简介".to_owned());
    data.phone = Some("+86 138 0000 0000".to_owned());
    data.extra_usernames = vec!["tester_extra".to_owned()];
    data.premium = true;
    data.emoji_status = Some(123);
    data.tabs = vec![
        crate::store::profile::ProfileTab {
            key: ProfileTabKey::Stories,
            count: 1,
        },
        crate::store::profile::ProfileTab {
            key: ProfileTabKey::Archived,
            count: 0,
        },
        crate::store::profile::ProfileTab {
            key: ProfileTabKey::Gifts,
            count: 1,
        },
        crate::store::profile::ProfileTab {
            key: ProfileTabKey::Groups,
            count: 1,
        },
        crate::store::profile::ProfileTab {
            key: ProfileTabKey::Members,
            count: 1,
        },
        crate::store::profile::ProfileTab {
            key: ProfileTabKey::Media,
            count: 1,
        },
        crate::store::profile::ProfileTab {
            key: ProfileTabKey::Files,
            count: 1,
        },
        crate::store::profile::ProfileTab {
            key: ProfileTabKey::Links,
            count: 1,
        },
        crate::store::profile::ProfileTab {
            key: ProfileTabKey::Music,
            count: 1,
        },
        crate::store::profile::ProfileTab {
            key: ProfileTabKey::Voice,
            count: 1,
        },
        crate::store::profile::ProfileTab {
            key: ProfileTabKey::Gifs,
            count: 1,
        },
    ];
    data
}

#[test]
fn hero_actions_match_profile_modes() {
    let mut data = test_profile();
    let state = ProfileUiState::default();
    assert_eq!(actions_for(&data, &state).len(), 5);
    data.kind = ProfileKind::Own;
    assert_eq!(actions_for(&data, &state).len(), 5);
    assert!(hero_height(&data) < hero_height(&test_profile()));
    data.kind = ProfileKind::Channel;
    data.joined = true;
    // 频道：既没有改资料权限、chat.can_be_reported 也没拿到 → 「编辑 / 举报」那格空着
    // （V1：入口可见性 = 权限判定，不画点了没反应的假按钮）。
    assert_eq!(actions_for(&data, &state).len(), 3);
    let mut without_discussion = ProfileUiState::default();
    without_discussion.has_discussion = false;
    assert_eq!(actions_for(&data, &without_discussion).len(), 3);
    // 允许侧：服务端说这个频道可举报时，多出「举报」一格。
    let mut reportable = data.clone();
    reportable.can_be_reported = true;
    assert_eq!(actions_for(&reportable, &state).len(), 4);
    let mut with_discussion = ProfileUiState::default();
    with_discussion.has_discussion = true;
    assert_eq!(actions_for(&reportable, &with_discussion).len(), 5);
    data.kind = ProfileKind::Group;
    assert_eq!(actions_for(&data, &state).len(), 3);
    data.kind = ProfileKind::Bot;
    assert_eq!(actions_for(&data, &state).len(), 5);
    data.kind = ProfileKind::Secret;
    assert_eq!(actions_for(&data, &state).len(), 5);
}

#[test]
fn copy_text_reaches_clipboard_and_emits_action() {
    let ctx = egui::Context::default();
    let mut emitted: Vec<ProfileUiAction> = Vec::new();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(160.0, 80.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut out = ProfileOutcome::default();
                copy_text(ui, "13800138000", &mut out);
                emitted = out.actions;
            });
        },
    );
    output.textures_delta.clear();
    assert_eq!(
        emitted,
        vec![ProfileUiAction::CopyText("13800138000".to_owned())]
    );
    // egui 0.37 把剪贴板写入放进 PlatformOutput.commands（eframe/egui-winit 负责落到系统剪贴板）。
    let commands = format!("{:?}", output.platform_output.commands);
    assert!(
        commands.contains("13800138000"),
        "剪贴板命令里没有手机号：{commands}"
    );
}

#[test]
fn shared_menu_items_follow_web_gating() {
    let mut state = ProfileUiState::default();
    request_shared_menu(&mut state, Pos2::ZERO, None, None, None);
    assert!(state.menu_request.is_none(), "没有 id / url 时不能弹空菜单");
    request_shared_menu(&mut state, Pos2::ZERO, Some(7), None, None);
    assert!(
        state.menu_request.is_none(),
        "只有 chat id 也不出「在聊天中查看」"
    );
    request_shared_menu(&mut state, Pos2::new(1.0, 2.0), Some(7), Some(8), None);
    assert_eq!(
        state
            .menu_request
            .as_ref()
            .map(|request| request.items.clone()),
        Some(vec![ProfileMenuItem::ViewInChat {
            chat_id: 7,
            message_id: 8,
        }])
    );
    request_shared_menu(&mut state, Pos2::ZERO, None, None, Some("  "));
    assert!(state.menu_request.is_none(), "空 url 不加入口");
    request_shared_menu(
        &mut state,
        Pos2::ZERO,
        Some(7),
        Some(8),
        Some("https://t.me/x"),
    );
    assert_eq!(
        state
            .menu_request
            .as_ref()
            .map(|request| request.items.len()),
        Some(2)
    );
}

#[test]
fn info_rows_expose_phone_username_and_id_copy_targets() {
    let mut data = test_profile();
    data.phone = Some("8613800138000".to_owned());
    data.username = Some("alice".to_owned());
    data.extra_usernames = vec!["alice2".to_owned()];
    let rows = info_rows(&data);
    // TDLib 的 user.phone_number 是不带加号的国家码串（8619938521535 这种），
    // 资料页显示 / 复制都走 phone::format_display（CopyableText 复制的也是
    // phoneDisplay），所以断言格式化后的显示与复制值，而不是原始数字。
    let phone = rows
        .iter()
        .find(|row| row.label == crate::i18n::tr("Phone", "手机号码"))
        .expect("手机号行应存在");
    assert_ne!(
        phone.value, "8613800138000",
        "手机号不能按原始数字上屏，必须走格式化"
    );
    assert!(
        phone.value.starts_with("+86"),
        "手机号应格式化成国际写法，实际 {}",
        phone.value
    );
    assert_eq!(phone.copy_value.as_deref(), Some(phone.value.as_str()));
    let username = rows
        .iter()
        .find(|row| row.bold && row.value == "alice")
        .expect("用户名行应存在");
    assert_eq!(username.copy_value.as_deref(), Some("@alice"));
    assert_eq!(username.extra_usernames, vec!["@alice2".to_owned()]);
    // 行首已有 @ 图标，文字不带 @；右键菜单复制仍给完整「@alice」和链接。
    let menu = info_row_menu_entries(username);
    let values: Vec<&str> = menu.iter().map(|entry| entry.value.as_str()).collect();
    assert_eq!(values, vec!["@alice", "https://t.me/alice"]);
    let id = rows
        .iter()
        .find(|row| row.label == "ID")
        .expect("ID 行应存在");
    assert_eq!(id.trailing, InfoRowTrailing::CopyButton);
    assert!(id.copy_value.is_some());
}

#[test]
fn outcome_syncs_legacy_fields_and_emits_typed_actions() {
    let mut out = ProfileOutcome::default();
    out.push(ProfileUiAction::OpenChat(77));
    assert_eq!(out.open_chat, Some(77));
    assert_eq!(out.actions, vec![ProfileUiAction::OpenChat(77)]);

    out.push(ProfileUiAction::Back);
    assert!(out.back);
}

#[test]
fn ui_state_owns_loading_errors_dialogs_and_optimistic_actions() {
    let mut data = test_profile();
    let mut state = ProfileUiState::default();
    state.sync_profile(&data);
    state.set_tab_loading_more(ProfileTabKey::Media, true);
    state.set_tab_error(ProfileTabKey::Files, Some("网络错误".to_owned()));
    assert!(state.tabs[&ProfileTabKey::Media].loading_more);
    assert_eq!(
        state.tabs[&ProfileTabKey::Files].error.as_deref(),
        Some("网络错误")
    );
    state.muted_override = Some(!data.muted);
    state.joined_override = Some(true);
    state.auto_delete_override = Some(86_400);
    state.dialog = ProfileDialog::SecretKey;
    state.close_dialog();
    assert_eq!(state.dialog, ProfileDialog::None);
    data.id += 1;
    state.sync_profile(&data);
    assert!(state.tabs.is_empty());
    assert_eq!(state.muted_override, None);
    assert_eq!(state.auto_delete_override, None);
}

#[test]
fn info_rows_include_note_business_hours_and_no_fake_zero_id() {
    let mut data = test_profile();
    data.id = 0;
    data.note = Some("联系人备注".to_owned());
    data.business = Some(BusinessInfo {
        address: "科技园路 1 号".to_owned(),
        latitude: 22.543,
        longitude: 114.057,
        hours: vec![("周一".to_owned(), "09:00–18:00".to_owned())],
        open_text: "营业中".to_owned(),
        is_open: true,
    });
    let rows = info_rows(&data);
    assert!(rows.iter().any(|row| row.value == "联系人备注"));
    assert!(rows
        .iter()
        .any(|row| row.trailing == InfoRowTrailing::ExternalLink));
    assert!(rows.iter().any(|row| row.kind == InfoRowKind::Hours));
    assert!(!rows.iter().any(|row| row.label == "ID"));
}

#[test]
fn identicon_hex_and_auto_delete_match_source_contract() {
    assert_eq!(identicon_grid(16), 8);
    assert_eq!(identicon_grid(17), 12);
    let rows = hex_rows(&[0xAB; 32]);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0][0], "AB AB AB AB");
    assert_eq!(rows[0][1], "AB AB AB AB");
    assert_eq!(hex_rows(&[])[0][0], "00 00 00 00");
    // 时长文案 Locale.FormatTtl：0 = ShortMessageLifetimeForever
    // 其它走官方 Seconds/Minutes/Hours/Days/Weeks/Months/Years（带 {0} 占位）。
    assert_eq!(
        auto_delete_label(0),
        crate::i18n::tr("ShortMessageLifetimeForever", "关闭")
    );
    assert_eq!(auto_delete_label(86_400), ttl_unit("Days", "{0} 天", 1));
    assert_eq!(
        auto_delete_label(2_678_400),
        ttl_unit("Months", "{0} 个月", 1)
    );
    // 7 天走 Weeks，15 天走「2 周 1 天」。
    assert_eq!(auto_delete_label(604_800), ttl_unit("Weeks", "{0} 周", 1));
    assert_eq!(
        auto_delete_label(15 * 86_400),
        format!(
            "{} {}",
            ttl_unit("Weeks", "{0} 周", 2),
            ttl_unit("Days", "{0} 天", 1)
        )
    );
}
#[test]

fn all_tabs_layout_headlessly_and_reserve_visible_height() {
    let data = test_profile();
    let settings = Settings::default();
    let ctx = egui::Context::default();
    let mut state = ProfileUiState::default();
    let mut heights = Vec::new();
    for index in 0..data.tabs.len() {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 720.0))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let top = ui.cursor().min.y;
                    let mut tab = index;
                    let _ =
                        profile_page_with_state(ui, &data, &mut tab, &settings, &mut state, &[]);
                    heights.push(ui.cursor().min.y - top);
                });
            },
        );
        output.textures_delta.clear();
    }
    assert_eq!(heights.len(), data.tabs.len());
    assert!(heights.iter().all(|height| *height > 0.0), "{heights:?}");
}

#[test]
fn user_more_menu_rows_follow_web_order_and_gating() {
    // test_profile 是联系人资料（is_contact = true，私聊 chat id 已知）。
    let mut data = test_profile();
    let rows = more_menu_rows(&data, false);
    assert_eq!(
        rows.iter().map(|row| row.action).collect::<Vec<_>>(),
        vec![
            MoreMenuAction::StartSecretChat,
            MoreMenuAction::Call,
            MoreMenuAction::AutoDelete,
            MoreMenuAction::ToggleProtectedContent,
            MoreMenuAction::ToggleBlock,
            MoreMenuAction::EditContact,
            MoreMenuAction::DeleteContact,
        ]
    );
    assert!(rows.iter().all(|row| !row.label.is_empty()));
    // openMoreMenu 分组：秘密聊天 / 呼叫 / 自动删除 / 屏蔽 / 联系人前各一条分隔线。
    assert!(!rows[0].divider_before);
    assert!(rows[1].divider_before);
    assert!(rows[2].divider_before);
    assert!(!rows[3].divider_before);
    assert!(rows[4].divider_before);
    assert!(rows[5].divider_before);
    assert!(!rows[6].divider_before);
    // danger 项：未屏蔽时「屏蔽」红字，删除联系人恒红字。
    assert!(rows[4].danger);
    assert!(!rows[5].danger);
    assert!(rows[6].danger);

    // 非联系人：没有编辑 / 删除联系人。
    data.is_contact = false;
    assert!(!more_menu_rows(&data, false).iter().any(|row| matches!(
        row.action,
        MoreMenuAction::EditContact | MoreMenuAction::DeleteContact
    )));

    // 已屏蔽 / 保护内容打开：文案随状态切换。
    data.is_contact = true;
    data.blocked = true;
    data.protected_content = true;
    let rows = more_menu_rows(&data, false);
    let block = rows
        .iter()
        .find(|row| row.action == MoreMenuAction::ToggleBlock)
        .expect("屏蔽项");
    assert!(!block.danger);
    let protected = rows
        .iter()
        .find(|row| row.action == MoreMenuAction::ToggleProtectedContent)
        .expect("保护内容项");
    // 文案跟随状态：protected = true 时用「启用分享」，而不是「禁止分享」。
    // 走 i18n 同一入口比较，避免测试依赖中文硬编码。
    assert_eq!(
        protected.label,
        crate::i18n::tr("EnableSharing", "允许分享")
    );
    assert_ne!(
        protected.label,
        crate::i18n::tr("DisableSharing", "禁止分享")
    );

    // 没有 chat id（联系人列表直接进入，等 createPrivateChat 回来）：保护内容不出现。
    data.chat_id = None;
    assert!(!more_menu_rows(&data, false)
        .iter()
        .any(|row| row.action == MoreMenuAction::ToggleProtectedContent));

    // 开发者选项：复制原始 JSON 三项排在最后，前面一条分隔线。
    data.chat_id = Some(42);
    let rows = more_menu_rows(&data, true);
    let first_copy = rows
        .iter()
        .position(|row| matches!(row.action, MoreMenuAction::CopyJson(_)))
        .expect("复制 JSON 项");
    assert!(rows[first_copy].divider_before);
    assert_eq!(rows.len(), first_copy + 3);
    assert_eq!(
        rows[first_copy..]
            .iter()
            .filter_map(|row| match row.action {
                MoreMenuAction::CopyJson(kind) => Some(kind),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec![
            ProfileCopyJsonKind::Chat,
            ProfileCopyJsonKind::User,
            ProfileCopyJsonKind::UserFull
        ]
    );

    // bot：can_join_groups 时「添加到群组或频道」排最前，独占一组。
    let mut bot = test_profile();
    bot.kind = ProfileKind::Bot;
    bot.is_contact = false;
    bot.bot = Some(BotPanel {
        can_join_groups: true,
        ..BotPanel::default()
    });
    let rows = more_menu_rows(&bot, false);
    assert_eq!(rows[0].action, MoreMenuAction::AddBotToGroup);
    assert!(!rows[0].divider_before);
    // bot / 已注销 / 支持账号都不是 userTypeRegular：没有「发起秘密聊天」。
    assert!(!rows
        .iter()
        .any(|row| row.action == MoreMenuAction::StartSecretChat));
    // 支持账号不显示添加 bot。
    bot.is_support = true;
    assert!(!more_menu_rows(&bot, false)
        .iter()
        .any(|row| row.action == MoreMenuAction::AddBotToGroup));
    // 频道/群组走 App 会话菜单；自己的资料页没有操作排；秘密聊天同样不弹。
    for kind in [ProfileKind::Channel, ProfileKind::Own, ProfileKind::Secret] {
        bot.kind = kind;
        assert!(more_menu_rows(&bot, false).is_empty(), "{kind:?}");
    }
}

#[test]
fn more_menu_placement_follows_click_point_and_clamps_to_viewport() {
    let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 720.0));
    let rows = more_menu_rows(&test_profile(), false);
    let dividers = rows.iter().filter(|row| row.divider_before).count() as f32;
    let size = more_menu_size(&rows);
    assert_eq!(
        size,
        Vec2::new(220.0, 5.0 * 2.0 + rows.len() as f32 * 32.0 + dividers * 9.0)
    );
    // 空间足够：从点击点向右下展开（openContextMenu(clientX, clientY)）。
    assert_eq!(
        more_menu_placement(Pos2::new(100.0, 100.0), size, viewport),
        Pos2::new(100.0, 100.0)
    );
    // 右侧放不下：翻到点击点左侧。
    assert_eq!(
        more_menu_placement(Pos2::new(700.0, 100.0), size, viewport),
        Pos2::new(700.0 - size.x, 100.0)
    );
    // 下方放不下：翻到点击点上方。
    assert_eq!(
        more_menu_placement(Pos2::new(100.0, 700.0), size, viewport),
        Pos2::new(100.0, 700.0 - size.y)
    );
    // 左上越界：夹到 6pt 视口边距。
    assert_eq!(
        more_menu_placement(Pos2::new(0.0, 0.0), size, viewport),
        Pos2::new(6.0, 6.0)
    );
}

#[test]
fn more_tile_opens_in_page_menu_without_app_action() {
    let data = test_profile();
    let mut state = ProfileUiState::default();
    let mut out = ProfileOutcome::default();
    let anchor = Pos2::new(42.0, 60.0);
    handle_action(ProfileAction::More, &data, &mut state, anchor, &mut out);
    assert!(state.more_open);
    assert_eq!(
        state.more_anchor,
        Some(anchor),
        "菜单锚点是点击处（web openContextMenu clientX/clientY），不是磁贴中心"
    );
    assert!(
        out.actions.is_empty(),
        "用户更多菜单是页面内 UI，不交给 App"
    );
    handle_action(ProfileAction::More, &data, &mut state, anchor, &mut out);
    assert!(!state.more_open);
    // 聊天资料仍沿用 App 的会话菜单动作。
    let mut chat = test_profile();
    chat.kind = ProfileKind::Channel;
    chat.joined = true;
    let mut out = ProfileOutcome::default();
    handle_action(ProfileAction::More, &chat, &mut state, anchor, &mut out);
    assert_eq!(out.actions, vec![ProfileUiAction::More(Some(42))]);
}

#[test]
fn hero_edit_tile_follows_can_change_info() {
    use crate::store::profile::{ProfileChatRights, ProfileMemberStatus};
    let mut data = test_profile();
    data.kind = ProfileKind::Group;
    data.joined = true;
    // 举报入口的第一层判定是 chat.can_be_reported（V1），仔细区分「能改」与「能举报」。
    data.can_be_reported = true;
    let state = ProfileUiState::default();

    // 普通成员且默认权限禁止改资料：不渲染「编辑」，改渲染「举报」。
    assert!(actions_for(&data, &state)
        .iter()
        .any(|b| b.action == ProfileAction::Report));
    assert!(!actions_for(&data, &state)
        .iter()
        .any(|b| b.action == ProfileAction::Edit));

    // 群主：渲染「编辑」，不再渲染「举报」。
    data.chat_rights = ProfileChatRights {
        member_status: ProfileMemberStatus::Creator,
        ..ProfileChatRights::default()
    };
    let actions = actions_for(&data, &state);
    assert!(actions.iter().any(|b| b.action == ProfileAction::Edit));
    assert!(!actions.iter().any(|b| b.action == ProfileAction::Report));

    // 动作层再判一次：没有权限时 Edit 不产出 EditChat。
    let mut state = ProfileUiState::default();
    let mut out = ProfileOutcome::default();
    let mut denied = test_profile();
    denied.kind = ProfileKind::Group;
    handle_action(
        ProfileAction::Edit,
        &denied,
        &mut state,
        Pos2::ZERO,
        &mut out,
    );
    assert!(
        !out.actions
            .iter()
            .any(|a| matches!(a, ProfileUiAction::EditChat(_))),
        "没权限时动作层必须拒绝"
    );
    let mut allowed = test_profile();
    allowed.kind = ProfileKind::Group;
    allowed.chat_rights = ProfileChatRights {
        member_status: ProfileMemberStatus::Creator,
        ..ProfileChatRights::default()
    };
    handle_action(
        ProfileAction::Edit,
        &allowed,
        &mut state,
        Pos2::ZERO,
        &mut out,
    );
    assert_eq!(out.actions, vec![ProfileUiAction::EditChat(42)]);
}

#[test]
fn deleted_avatar_uses_archive_gradient() {
    let (top, bottom) = crate::ui::components::avatars::deleted_colors();
    assert_eq!(top, Color32::from_rgb(0xB8, 0xC2, 0xCC));
    assert_eq!(bottom, Color32::from_rgb(0x9E, 0xAA, 0xB5));
}

#[test]
fn saved_music_card_renders_cover_headlessly() {
    let mut data = test_profile();
    data.saved_music = Some(crate::store::profile::MusicRow {
        title: "城市夜航".to_owned(),
        performer: "林晚".to_owned(),
        duration: 214,
        cover: Some(crate::store::models::AvatarPhoto {
            id: 0,
            mini: None,
            file_id: 4242,
            local_path: None,
        }),
        file_id: None,
        file_size: 0,
        message_id: None,
        chat_id: None,
    });
    let settings = Settings::default();
    let ctx = egui::Context::default();
    let mut state = ProfileUiState::default();
    let mut tab = 0;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 720.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut out =
                    profile_page_with_state(ui, &data, &mut tab, &settings, &mut state, &[]);
                out.actions.clear();
            });
        },
    );
    output.textures_delta.clear();
}

#[test]
fn protected_content_confirm_targets_inverse_of_enable() {
    // ProtectedContentDialog.onConfirm：has_protected_content = !enable。
    assert!(
        !protected_content_target(true),
        "允许分享 = has_protected_content(false)"
    );
    assert!(
        protected_content_target(false),
        "禁用分享 = has_protected_content(true)"
    );
}

#[test]
fn protected_content_dialog_renders_in_both_states() {
    let data = test_profile();
    let settings = Settings::default();
    let ctx = egui::Context::default();
    for enable in [true, false] {
        let mut state = ProfileUiState::default();
        state.sync_profile(&data);
        state.dialog = ProfileDialog::ProtectedContent { enable };
        let mut tab = 0;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 720.0))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ =
                        profile_page_with_state(ui, &data, &mut tab, &settings, &mut state, &[]);
                });
            },
        );
        output.textures_delta.clear();
        assert_eq!(
            state.dialog,
            ProfileDialog::ProtectedContent { enable },
            "渲染后弹层应保持打开（enable = {enable}）"
        );
    }
}

#[test]
fn secret_lock_shows_only_for_secret_profiles() {
    // 允许一侧：秘密聊天必须画锁。
    assert!(shows_secret_lock(ProfileKind::Secret));
    // 拒绝一侧：其余资料种类都不画锁。
    for kind in [
        ProfileKind::Own,
        ProfileKind::User,
        ProfileKind::Bot,
        ProfileKind::Channel,
        ProfileKind::Group,
    ] {
        assert!(!shows_secret_lock(kind), "{kind:?} 不该画秘密聊天锁");
    }
}

#[test]
fn secret_ttl_title_uses_unigram_message_lifetime_key() {
    // 卡片第一行与弹窗标题共用同一个 key：
    // SecretLifetime → MessageLifetime。
    assert_eq!(
        secret_ttl_title(),
        crate::i18n::tr("MessageLifetime", "阅后即焚计时器")
    );
    assert_eq!(
        auto_delete_dialog_title(ProfileKind::Secret),
        crate::i18n::tr("MessageLifetime", "阅后即焚计时器")
    );
    // 非秘密会话保持「自动删除消息」（AutoDeleteMessages），不被顺手改掉。
    assert_eq!(
        auto_delete_dialog_title(ProfileKind::User),
        crate::i18n::tr("AutoDeleteMessages", "自动删除消息")
    );
    assert_ne!(
        auto_delete_dialog_title(ProfileKind::User),
        auto_delete_dialog_title(ProfileKind::Secret)
    );
}

#[test]
fn secret_profile_hero_and_card_render_headlessly() {
    // 秘密聊天走锁 + 秘密聊天卡这条分支：headless 渲染一遍，证明绘制路径不 panic
    // （锁的坐标，以及锁宽进入 extras 后的昵称换行计算都在 identity_column 里）。
    let mut data = test_profile();
    data.kind = ProfileKind::Secret;
    data.auto_delete_seconds = 86_400;
    let settings = Settings::default();
    let ctx = egui::Context::default();
    let mut state = ProfileUiState::default();
    state.sync_profile(&data);
    let mut tab = 0;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 720.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut out =
                    profile_page_with_state(ui, &data, &mut tab, &settings, &mut state, &[]);
                out.actions.clear();
            });
        },
    );
    output.textures_delta.clear();
    assert!(shows_secret_lock(data.kind));
}

/// 回归（问题 1/4）：资料页不做「先点一下」预热，直接从简介文字上起手纵向拖拽，
/// 也必须滚动；到最底后继续拖不能滚出边界（过滚已关，clamped 始终等于 max）。
#[test]
fn profile_first_touch_drag_on_text_scrolls_and_stops_at_bottom() {
    use eframe::egui::{Event, Modifiers, PointerButton, TouchDeviceId, TouchId, TouchPhase};
    let touch = |phase, pos| Event::Touch {
        device_id: TouchDeviceId(0),
        id: TouchId(0),
        phase,
        pos,
        force: None,
    };
    let data = test_profile();
    let settings = Settings::default();
    let ctx = egui::Context::default();
    let _ = crate::theme::setup(&ctx);
    ctx.data_mut(|d| {
        d.insert_temp(
            crate::ui::layout::frost::handle_id(),
            crate::ui::layout::frost::Frost::new(),
        )
    });
    let mut state = ProfileUiState::default();
    let last_offset = std::cell::Cell::new(0.0f32);
    let mut tab = 0usize;
    let mut raw = egui::RawInput::default();
    raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(390.0, 780.0)));
    let mut frame = |events: Vec<Event>, t: f64| {
        raw.time = Some(t);
        raw.events = events;
        let mut out = ctx.run_ui(raw.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut o =
                    profile_page_with_state(ui, &data, &mut tab, &settings, &mut state, &[]);
                o.actions.clear();
            });
        });
        out.textures_delta.clear();
        last_offset.set(state.scroll_offset);
    };
    // 平时渲染几帧；没有预先点过屏幕（has_touch_screen 仍为 false）。
    for i in 0..4 {
        frame(vec![], -0.2 + i as f64 * 0.01);
    }
    let p = Pos2::new(200.0, 500.0);
    frame(
        vec![
            touch(TouchPhase::Start, p),
            Event::PointerMoved(p),
            Event::PointerButton {
                pos: p,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        0.0,
    );
    for i in 1..=15 {
        let pos = Pos2::new(p.x, p.y - i as f32 * 15.0);
        frame(
            vec![touch(TouchPhase::Move, pos), Event::PointerMoved(pos)],
            i as f64 * 0.02,
        );
    }
    assert!(
        last_offset.get() > 0.0,
        "资料页首次触摸从文字上起手也应滚动，实际偏移 {}",
        last_offset.get()
    );
    let pos = Pos2::new(p.x, p.y - 225.0);
    frame(
        vec![
            touch(TouchPhase::End, pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
            Event::PointerGone,
        ],
        0.32,
    );
    for i in 1..=20 {
        frame(vec![], 0.32 + i as f64 * 0.02);
    }
    assert!(last_offset.get() > 0.0, "惯性滚动应继续推进");
    // 主题关闭了橡皮筋过滚：页尾不会出现「还能拖但文字不动」的额外位移。
    assert!(
        !ctx.global_style().spacing.scroll.kinetic.rubber_band,
        "资料页滚动到底后必须硬停，不能再被橡皮筋拖出空白"
    );
}
