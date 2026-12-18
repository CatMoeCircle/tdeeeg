//! 附件菜单的纯函数单测（AGENTS.md H4）：可见项判定 + 选中动作映射。
//!
//! 可见项：权限 / 会话类型 / 编辑态都由 store::permissions::SendRights::attach() 折算成
//! AttachRights 的七个布尔值，UI 只按布尔值决定渲染，所以这里只断言「给什么布尔值就出什么项」。
//! 面板外观 / 定位 / 键盘由通用菜单宿主（components::context_menu）自带单测覆盖，这里不再重复。

use super::menu::{action_for, visible_items, AttachMenuAction, AttachMenuItem};
use crate::store::permissions::AttachRights;

/// 允许全部七项。
fn allowed() -> AttachRights {
    AttachRights {
        photo: true,
        file: true,
        music: true,
        checklist: true,
        poll: true,
        contact: true,
        location: true,
    }
}

/// 一项都不允许（权限对象缺失时也走这个形态：未知按放开处理由数据层负责）。
fn denied() -> AttachRights {
    AttachRights::default()
}

#[test]
fn everything_forbidden_renders_no_item() {
    assert!(visible_items(&denied()).is_empty());
}

#[test]
fn everything_allowed_keeps_web_order() {
    assert_eq!(
        visible_items(&allowed()),
        vec![
            AttachMenuItem::Photo,
            AttachMenuItem::File,
            AttachMenuItem::Music,
            AttachMenuItem::Checklist,
            AttachMenuItem::Poll,
            AttachMenuItem::Contact,
            AttachMenuItem::Location,
        ]
    );
}

#[test]
fn only_allowed_items_render_in_fixed_order() {
    let rights = AttachRights {
        photo: true,
        music: true,
        poll: true,
        ..AttachRights::default()
    };
    assert_eq!(
        visible_items(&rights),
        vec![
            AttachMenuItem::Photo,
            AttachMenuItem::Music,
            AttachMenuItem::Poll,
        ]
    );
}

#[test]
fn locked_checklist_only_asks_for_premium() {
    assert_eq!(
        action_for(AttachMenuItem::Checklist, true),
        AttachMenuAction::PremiumRequired
    );
    assert_eq!(
        action_for(AttachMenuItem::Checklist, false),
        AttachMenuAction::Checklist
    );
    // 其余六项与 Premium 无关。
    assert_eq!(
        action_for(AttachMenuItem::Photo, true),
        AttachMenuAction::Photo
    );
    assert_eq!(
        action_for(AttachMenuItem::File, true),
        AttachMenuAction::File
    );
    assert_eq!(
        action_for(AttachMenuItem::Music, true),
        AttachMenuAction::Music
    );
    assert_eq!(
        action_for(AttachMenuItem::Poll, true),
        AttachMenuAction::Poll
    );
    assert_eq!(
        action_for(AttachMenuItem::Contact, true),
        AttachMenuAction::Contact
    );
    assert_eq!(
        action_for(AttachMenuItem::Location, true),
        AttachMenuAction::Location
    );
}

#[test]
fn premium_lock_leaves_every_other_action_untouched() {
    // 锁定只在清单项生效：同一份 rights 下其余项在锁 / 未锁两种状态下动作一致。
    for item in [
        AttachMenuItem::Photo,
        AttachMenuItem::File,
        AttachMenuItem::Music,
        AttachMenuItem::Poll,
        AttachMenuItem::Contact,
        AttachMenuItem::Location,
    ] {
        assert_eq!(action_for(item, true), action_for(item, false));
    }
}
