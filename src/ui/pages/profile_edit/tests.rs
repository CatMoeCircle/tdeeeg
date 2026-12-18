//! 单元测试：草稿同步、分区可见性、二级页渲染冒烟。
//!
//! 覆盖草稿同步、分区可见性和二级页渲染冒烟。

use eframe::egui::{self, Pos2, Rect, Vec2};

use super::*;

fn data() -> GroupEditData {
    GroupEditData {
        chat_id: -1001234567890,
        title: "测试群".to_owned(),
        description: "简介".to_owned(),
        about_max: ABOUT_DEFAULT_MAX,
        kind: GroupKind::Supergroup,
        is_creator: true,
        can_change_info: true,
        can_invite_users: true,
        can_restrict_members: true,
        member_count: 42,
        admin_count: 3,
        banned_count: 1,
        invite_links_count: 2,
        boost_level: 2,
        min_auto_translate_level: 1,
        is_all_history_available: true,
        permissions: GroupPermissions::default(),
        ..Default::default()
    }
}

fn render(data: &GroupEditData, state: &mut GroupEditState) -> GroupEditOutcome {
    let ctx = egui::Context::default();
    let mut out = GroupEditOutcome::default();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 720.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                out = group_edit_page(ui, data, state);
            });
        },
    );
    output.textures_delta.clear();
    out
}

#[test]
fn sync_uses_direct_messages_and_accent_from_data() {
    let mut state = GroupEditState::default();
    let mut d = data();
    d.direct_messages_enabled = true;
    d.direct_messages_star_count = 7;
    d.accent_color_id = 3;
    d.profile_accent_color_id = 5;
    state.sync(&d);
    assert!(state.dm_enabled);
    assert_eq!(state.dm_stars, 7);
    assert_eq!(state.name_color, 3);
    assert_eq!(state.profile_color, 5);
    // 换聊天重置草稿里的弹窗状态。
    state.invite_edit = Some(InviteLinkDraft::default());
    d.chat_id = 8;
    state.sync(&d);
    assert!(state.invite_edit.is_none());
}

#[test]
fn invite_edit_draft_renders_on_invite_links_page() {
    let d = data();
    let mut state = GroupEditState::default();
    state.sync(&d);
    state.page = GroupEditPage::InviteLinks;
    state.invite_edit = Some(InviteLinkDraft {
        link: "https://t.me/+abc".to_owned(),
        name: "vip".to_owned(),
        member_limit: 10,
        expiration_date: 1_700_000_000,
        creates_join_request: false,
    });
    let out = render(&d, &mut state);
    // 只是打开弹窗，不应该在没有点「保存」时产出动作。
    assert!(!out
        .actions
        .iter()
        .any(|action| matches!(action, GroupEditAction::SaveInviteLink { .. })));
}

#[test]
fn sync_uses_new_chat_and_resets_drafts() {
    let mut state = GroupEditState::default();
    let mut d = data();
    state.sync(&d);
    assert_eq!(state.title, "测试群");
    state.title = "草稿".to_owned();
    d.chat_id = 7;
    d.title = "另一个群".to_owned();
    state.sync(&d);
    assert_eq!(state.title, "另一个群");
    assert_eq!(state.page, GroupEditPage::Root);
}

#[test]
fn visibility_rules_match_web_computed() {
    let mut d = data();
    assert!(shows_type_row(&d));
    assert!(!shows_discussion_row(&d));
    assert!(shows_history_row(&d));
    assert!(shows_invite_links(&d));
    assert!(shows_permissions(&d));
    assert!(shows_blacklist(&d));
    assert!(shows_event_log(&d));
    assert!(shows_topics(&d));

    // 公开用户名会隐藏历史 / 邀请链接行。
    d.has_username = true;
    assert!(!shows_history_row(&d));
    assert!(!shows_invite_links(&d));

    // 频道：无历史 / 权限 / 话题行，有讨论 / 私信 / 自动翻译行。
    let mut channel = data();
    channel.kind = GroupKind::Channel;
    assert!(shows_discussion_row(&channel));
    assert!(shows_direct_messages(&channel));
    assert!(shows_auto_translate(&channel));
    assert!(!shows_history_row(&channel));
    assert!(!shows_permissions(&channel));
    assert!(!shows_blacklist(&channel));
    assert!(!shows_topics(&channel));

    // 基本群：历史 / 权限行仅创建者可见，无黑名单 / 统计 / 近期操作。
    let mut basic = data();
    basic.kind = GroupKind::BasicGroup;
    basic.is_creator = false;
    basic.can_restrict_members = true;
    assert!(!shows_history_row(&basic));
    assert!(!shows_permissions(&basic));
    assert!(!shows_blacklist(&basic));
    assert!(!shows_stats(&basic));
    assert!(!shows_event_log(&basic));
}

#[test]
fn media_master_switch_matches_web() {
    let mut permissions = GroupPermissions::default();
    assert!(permissions.media_all_on());
    permissions.set_all_media(false);
    assert_eq!(permissions.media_enabled_count(), 0);
    assert!(!permissions.media_all_on());
    permissions.can_send_photos = true;
    assert_eq!(permissions.media_enabled_count(), 1);
}

#[test]
fn topics_layout_roundtrip() {
    assert_eq!(
        TopicsLayout::from_flags(false, true, true),
        TopicsLayout::Tabs
    );
    assert_eq!(
        TopicsLayout::from_flags(true, true, false),
        TopicsLayout::Sidebar
    );
    assert_eq!(
        TopicsLayout::from_flags(true, false, true),
        TopicsLayout::Tabs
    );
    assert_eq!(
        TopicsLayout::from_flags(true, false, false),
        TopicsLayout::List
    );
    for layout in [
        TopicsLayout::Tabs,
        TopicsLayout::Sidebar,
        TopicsLayout::List,
    ] {
        assert_eq!(TopicsLayout::from_index(layout.index()), layout);
    }
}

#[test]
fn auto_translate_lock_depends_on_boost_level() {
    let mut d = data();
    d.boost_level = 0;
    d.min_auto_translate_level = 1;
    assert!(auto_translate_locked(&d));
    d.boost_level = 1;
    assert!(!auto_translate_locked(&d));
    assert!(type_summary(&d).contains("私密"));
}

#[test]
fn page_keys_roundtrip_for_debug_hook() {
    for (key, page) in [
        ("type", GroupEditPage::Type),
        ("linked-chat", GroupEditPage::LinkedChat),
        ("permissions", GroupEditPage::Permissions),
        ("admins", GroupEditPage::Admins),
        ("members", GroupEditPage::Members),
        ("blacklist", GroupEditPage::Blacklist),
        ("event-log", GroupEditPage::EventLog),
        ("appearance", GroupEditPage::Appearance),
        ("direct-messages", GroupEditPage::DirectMessages),
        ("topics", GroupEditPage::Topics),
        ("invite-links", GroupEditPage::InviteLinks),
        ("boost", GroupEditPage::Boost),
        ("stats", GroupEditPage::Stats),
        ("reactions", GroupEditPage::Reactions),
    ] {
        assert_eq!(GroupEditPage::from_key(key), Some(page));
    }
    assert_eq!(GroupEditPage::from_key("nope"), None);
}

#[test]
fn root_and_every_subpage_render_headlessly() {
    let d = data();
    let mut state = GroupEditState::default();
    render(&d, &mut state);
    let pages = [
        GroupEditPage::Type,
        GroupEditPage::LinkedChat,
        GroupEditPage::Permissions,
        GroupEditPage::Admins,
        GroupEditPage::Members,
        GroupEditPage::Blacklist,
        GroupEditPage::EventLog,
        GroupEditPage::Appearance,
        GroupEditPage::DirectMessages,
        GroupEditPage::Topics,
        GroupEditPage::InviteLinks,
        GroupEditPage::Boost,
        GroupEditPage::Stats,
        GroupEditPage::Reactions,
    ];
    for page in pages {
        state.page = page;
        let out = render(&d, &mut state);
        let _ = out;
    }
    // 空数据 / 加载中 / 错误态也不能 panic。
    let empty = GroupEditData {
        chat_id: 1,
        kind: GroupKind::BasicGroup,
        loading: true,
        ..Default::default()
    };
    let mut state = GroupEditState::default();
    render(&empty, &mut state);
    let error = GroupEditData {
        chat_id: 2,
        load_error: Some("加载失败".to_owned()),
        ..Default::default()
    };
    render(&error, &mut state);
}

// ── 权限判定（V1：单一出处 + 允许 / 拒绝两侧）────────────────────

/// 构造成员行（权限位显式传入，测试不依赖 TDLib）。
fn member(
    id: i64,
    username: &str,
    is_admin: bool,
    is_creator: bool,
    can_be_edited: bool,
    is_self: bool,
) -> GroupMemberRow {
    GroupMemberRow {
        id,
        name: format!("用户{id}"),
        deleted: false,
        accent: 0,
        photo: None,
        status: String::new(),
        username: username.to_owned(),
        is_admin,
        is_creator,
        can_be_edited,
        is_self,
    }
}

#[test]
fn owner_gets_promote_and_remove_for_plain_member() {
    let d = data(); // is_creator = true
    let target = member(7, "alice", false, false, false, false);
    let actions = member_menu_actions(&d, GroupEditPage::Members, &target);
    assert_eq!(
        actions,
        vec![
            MemberMenuAction::OpenProfile,
            MemberMenuAction::CopyUsername,
            MemberMenuAction::CopyUserLink,
            MemberMenuAction::Promote,
            MemberMenuAction::Remove,
        ]
    );
}

/// 头像接入回归：成员 / 管理员 / 讨论组 / 助推者 / 事件日志与管理员弹窗
/// 在带照片数据时都能正常渲染（照片未落盘时走占位，不 panic）。
#[test]
fn avatar_pages_render_with_photo_fields() {
    let photo = crate::store::models::AvatarPhoto {
        id: 1,
        ..Default::default()
    };
    let mut d = data();
    d.members = vec![GroupMemberRow {
        id: 7,
        name: "阿泽".to_owned(),
        deleted: false,
        accent: 1,
        photo: Some(photo.clone()),
        status: "成员".to_owned(),
        username: "aze".to_owned(),
        is_admin: false,
        is_creator: false,
        can_be_edited: false,
        is_self: false,
    }];
    d.admins = d.members.clone();
    d.banned = d.members.clone();
    d.linked_chat_id = -10042;
    d.linked_chat_title = "讨论组".to_owned();
    d.linked_chat_photo = Some(photo.clone());
    d.linked_candidates = vec![GroupChatChoice {
        id: -10043,
        title: "候选群".to_owned(),
        accent: 2,
        photo: Some(photo.clone()),
    }];
    d.boosters = vec![GroupBoostRow {
        id: "boost-1".to_owned(),
        user_id: 7,
        name: "阿泽".to_owned(),
        accent: 1,
        photo: Some(photo.clone()),
        count: 2,
        date: "2026-12-16".to_owned(),
    }];
    d.event_log = vec![GroupEventRow {
        id: 1,
        time: "14:20".to_owned(),
        actor: "阿泽".to_owned(),
        sender_user_id: 7,
        sender_chat_id: 0,
        photo: Some(photo.clone()),
        action: "修改了群组名称".to_owned(),
    }];
    let mut state = GroupEditState::default();
    for page in [
        GroupEditPage::Members,
        GroupEditPage::Admins,
        GroupEditPage::Blacklist,
        GroupEditPage::LinkedChat,
        GroupEditPage::Boost,
        GroupEditPage::EventLog,
    ] {
        state.page = page;
        let _ = render(&d, &mut state);
    }
    state.page = GroupEditPage::Admins;
    state.admin_edit = Some(AdminEditDraft {
        user_id: 7,
        name: "阿泽".to_owned(),
        photo: Some(photo),
        custom_title: String::new(),
        rights: AdminRights::default(),
        existing: true,
    });
    let _ = render(&d, &mut state);
}

#[test]
fn owner_cannot_promote_or_remove_creator_and_self() {
    let d = data();
    let creator = member(7, "", true, true, false, false);
    let actions = member_menu_actions(&d, GroupEditPage::Members, &creator);
    assert!(!actions.contains(&MemberMenuAction::Promote));
    assert!(!actions.contains(&MemberMenuAction::Remove));
    let me = member(7, "", false, false, false, true);
    let actions = member_menu_actions(&d, GroupEditPage::Members, &me);
    assert!(!actions.contains(&MemberMenuAction::Promote));
    assert!(!actions.contains(&MemberMenuAction::Remove));
}

#[test]
fn admin_rights_drive_member_menu_both_ways() {
    let mut d = data();
    d.is_creator = false;
    d.can_promote_members = true;
    d.can_restrict_members = true;
    let target = member(7, "", false, false, false, false);
    let actions = member_menu_actions(&d, GroupEditPage::Members, &target);
    assert!(actions.contains(&MemberMenuAction::Promote));
    assert!(actions.contains(&MemberMenuAction::Remove));
    // 拒绝侧：管理员没有 promote / restrict 位。
    d.can_promote_members = false;
    d.can_restrict_members = false;
    let actions = member_menu_actions(&d, GroupEditPage::Members, &target);
    assert!(!actions.contains(&MemberMenuAction::Promote));
    assert!(!actions.contains(&MemberMenuAction::Remove));
    assert_eq!(actions, vec![MemberMenuAction::OpenProfile]);
}

#[test]
fn plain_member_gets_no_admin_actions() {
    let mut d = data();
    d.is_creator = false;
    d.can_change_info = false;
    d.can_restrict_members = false;
    d.can_promote_members = false;
    let target = member(7, "bob", false, false, false, false);
    let actions = member_menu_actions(&d, GroupEditPage::Members, &target);
    assert_eq!(
        actions,
        vec![
            MemberMenuAction::OpenProfile,
            MemberMenuAction::CopyUsername,
            MemberMenuAction::CopyUserLink,
        ]
    );
}

#[test]
fn channel_subscriber_menu_matches_channel_kind() {
    let mut d = data();
    d.kind = GroupKind::Channel;
    let target = member(7, "news", false, false, false, false);
    let actions = member_menu_actions(&d, GroupEditPage::Members, &target);
    assert!(actions.contains(&MemberMenuAction::CopyUserLink));
    assert!(actions.contains(&MemberMenuAction::Promote));
    assert!(actions.contains(&MemberMenuAction::Remove));
    // 封禁列表页只给「加回 / 从列表移除」。
    let banned = member(8, "", false, false, false, false);
    let actions = member_menu_actions(&d, GroupEditPage::Blacklist, &banned);
    assert_eq!(
        actions,
        vec![
            MemberMenuAction::OpenProfile,
            MemberMenuAction::AddBack,
            MemberMenuAction::DeleteFromList,
        ]
    );
}

#[test]
fn admins_page_requires_editable_admin() {
    let d = data();
    let editable = member(9, "", true, false, true, false);
    let actions = member_menu_actions(&d, GroupEditPage::Admins, &editable);
    assert!(actions.contains(&MemberMenuAction::EditRights));
    assert!(actions.contains(&MemberMenuAction::Demote));
    let locked = member(10, "", true, false, false, false);
    let actions = member_menu_actions(&d, GroupEditPage::Admins, &locked);
    assert!(!actions.contains(&MemberMenuAction::EditRights));
    assert!(!actions.contains(&MemberMenuAction::Demote));
    let creator = member(1, "", true, true, false, false);
    let actions = member_menu_actions(&d, GroupEditPage::Admins, &creator);
    assert!(!actions.contains(&MemberMenuAction::Demote));
}

#[test]
fn blacklist_actions_need_restrict_rights() {
    let mut d = data();
    // 群主恒有 restrict 位，这里要看「只有 restrict 位」的分支，所以先去掉群主身份。
    d.is_creator = false;
    d.can_restrict_members = false;
    let banned = member(8, "spam", false, false, false, false);
    let actions = member_menu_actions(&d, GroupEditPage::Blacklist, &banned);
    assert!(!actions.contains(&MemberMenuAction::AddBack));
    assert!(!actions.contains(&MemberMenuAction::DeleteFromList));
    assert!(actions.contains(&MemberMenuAction::CopyUsername));
}

#[test]
fn bot_member_rows_are_promotable_like_users() {
    // 机器人就是 is_admin=false 的普通成员位：群主可以提升它。
    let d = data();
    let bot = member(42, "my_bot", false, false, false, false);
    let actions = member_menu_actions(&d, GroupEditPage::Members, &bot);
    assert!(actions.contains(&MemberMenuAction::Promote));
}

#[test]
fn empty_data_is_fail_closed() {
    // 私聊 / 机器人 / 未加载数据进不了编辑页（store::profile::can_edit_chat_info 拒绝），
    // 这里保证即使数据为空也不给任何管理动作。
    let d = GroupEditData::default();
    let target = member(7, "", false, false, false, false);
    for page in [
        GroupEditPage::Members,
        GroupEditPage::Admins,
        GroupEditPage::Blacklist,
    ] {
        let actions = member_menu_actions(&d, page, &target);
        assert_eq!(actions, vec![MemberMenuAction::OpenProfile], "{page:?}");
    }
    assert!(!can_promote_members(&d));
    assert!(!can_restrict_members(&d));
}

#[test]
fn chat_member_rows_have_no_profile_entry() {
    // messageSenderChat 的成员 id 是负数：没有用户资料页，但复制 / 管理动作仍可按权限给。
    let d = data();
    let chat = member(-1001, "", false, false, false, false);
    let actions = member_menu_actions(&d, GroupEditPage::Members, &chat);
    assert!(!actions.contains(&MemberMenuAction::OpenProfile));
    assert!(actions.contains(&MemberMenuAction::Remove));
}
