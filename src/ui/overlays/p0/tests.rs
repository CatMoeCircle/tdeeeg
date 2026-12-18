//! p0 宿主的纯状态单测：打开/关闭、去重、搜索过滤、几何与校验。

use std::collections::BTreeSet;

use eframe::egui::{self, Pos2, Rect, Vec2};

use crate::store::message::MessageView;
use crate::store::models::{ChatItem, ContactItem};

use super::common::{visible_chats, visible_contacts};
use super::compose::map_rect;
use super::host::P0Ui;
use super::state::{ChecklistDraft, ForwardDraft, LocationDraft, P0Action, P0Dialog, ReportReason};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::message::MessageContent;

    fn contact(id: i64, name: &str, username: &str) -> ContactItem {
        ContactItem {
            id,
            name: name.into(),
            username: Some(username.into()),
            ..Default::default()
        }
    }

    fn chat(id: i64, title: &str) -> ChatItem {
        ChatItem {
            id,
            title: title.into(),
            ..Default::default()
        }
    }

    #[test]
    fn open_methods_reset_stale_form_state() {
        let mut ui = P0Ui::default();
        ui.form_submitted = true;
        ui.open_report(9);
        assert!(
            matches!(ui.dialog, Some(P0Dialog::Report(ref draft)) if draft.message_id == 9 && draft.reason.is_none())
        );
        assert!(!ui.form_submitted);
        ui.open_poll(1);
        assert!(matches!(
            ui.dialog,
            Some(P0Dialog::Poll { chat_id: 1, ref draft }) if draft.options.len() == 2
        ));
        ui.close_dialog();
        assert!(!ui.is_open());
    }

    #[test]
    fn delete_and_forward_deduplicate_ids_without_reordering() {
        let mut ui = P0Ui::default();
        ui.open_delete(vec![8, 3, 8, 5], true);
        assert_eq!(
            ui.dialog,
            Some(P0Dialog::Delete {
                ids: vec![8, 3, 5],
                // 可 revoke 时默认勾选「也为对方删除」（DeleteMessagesPopup
                // 的 `IsChecked = true`）。
                revoke: true,
                can_revoke: true
            })
        );
        ui.open_forward(vec![4, 4, 2]);
        assert_eq!(
            ui.dialog,
            Some(P0Dialog::Forward(ForwardDraft {
                message_ids: vec![4, 2],
                share_link: None,
                query: String::new(),
                selected: BTreeSet::new(),
                comment: String::new(),
            }))
        );
    }

    #[test]
    fn forward_targets_toggle_independently() {
        let mut draft = ForwardDraft::default();
        draft.toggle_target(7);
        draft.toggle_target(9);
        assert_eq!(
            draft.selected.iter().copied().collect::<Vec<_>>(),
            vec![7, 9]
        );
        draft.toggle_target(7);
        assert_eq!(draft.selected.iter().copied().collect::<Vec<_>>(), vec![9]);
    }

    /// 分享贴纸包链接复用同一个转发页：只把“待转发消息”换成一条链接。
    #[test]
    fn share_link_reuses_forward_dialog() {
        let mut ui = P0Ui::default();
        ui.open_share_link("https://t.me/addstickers/cats".to_owned());
        let Some(P0Dialog::Forward(draft)) = ui.dialog else {
            panic!("应复用转发弹窗");
        };
        assert_eq!(
            draft.share_link.as_deref(),
            Some("https://t.me/addstickers/cats")
        );
        assert!(draft.message_ids.is_empty());
        assert!(draft.selected.is_empty());
    }

    #[test]
    fn scheduled_manager_open_returns_load_action() {
        let mut ui = P0Ui::default();
        assert_eq!(
            ui.open_scheduled_manager(77),
            P0Action::LoadScheduled { chat_id: 77 }
        );
        assert_eq!(ui.dialog, Some(P0Dialog::ScheduledManager { chat_id: 77 }));
    }

    #[test]
    fn contact_and_chat_search_filters_and_limits_results() {
        let contacts = vec![contact(1, "Alice", "ali"), contact(2, "Bob", "bobby")];
        assert_eq!(
            visible_contacts(&contacts, "ALI")
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            vec![1]
        );
        let chats = vec![chat(1, "One"), chat(2, "Two"), chat(3, "Other")];
        assert_eq!(
            visible_chats(&chats.iter().collect::<Vec<_>>(), "", Some(1))
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        let many = (0..100).map(|id| chat(id, "same")).collect::<Vec<_>>();
        assert_eq!(
            visible_chats(&many.iter().collect::<Vec<_>>(), "same", None).len(),
            80
        );
    }

    #[test]
    fn location_validation_and_pan_are_bounded() {
        let mut draft = LocationDraft::default();
        assert!(draft.coordinates().is_some());
        draft.latitude = "91".into();
        assert!(draft.coordinates().is_none());
        draft.latitude = "89".into();
        draft.longitude = "179".into();
        draft.pan(Vec2::new(10_000.0, 10_000.0));
        let (latitude, longitude) = draft.coordinates().unwrap();
        assert!((-90.0..=90.0).contains(&latitude));
        assert!((-180.0..=180.0).contains(&longitude));
    }

    #[test]
    fn map_geometry_shrinks_only_vertically() {
        let container = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(400.0, 500.0));
        let rect = map_rect(container);
        assert_eq!(rect.width(), 400.0);
        assert_eq!(rect.height(), 240.0);
        assert_eq!(rect.min, container.min);
    }

    #[test]
    fn checklist_normalization_and_report_keys_are_stable() {
        let mut draft = ChecklistDraft::new();
        draft.title = " 清单 ".into();
        draft.tasks = vec![" 甲 ".into(), " ".into(), "乙".into()];
        assert!(draft.is_valid());
        assert_eq!(draft.normalized_tasks(), vec!["甲", "乙"]);
        assert_eq!(ReportReason::ChildAbuse.key(), "child_abuse");
        assert_eq!(ReportReason::ALL.len(), 6);
    }

    #[test]
    fn message_selection_is_owned_by_p0_ui() {
        let mut ui = P0Ui::default();
        assert!(ui.toggle_selection(12));
        assert!(ui.selection.contains(12));
        ui.clear_selection();
        assert!(ui.selection.is_empty());
    }

    #[test]
    fn centered_message_does_not_open_menu() {
        let mut message = MessageView {
            id: 1,
            content: MessageContent::Service(Default::default()),
            ..Default::default()
        };
        let _ = &mut message;
        let ctx = egui::Context::default();
        let mut ui = P0Ui::default();
        ui.open_message_menu(
            &ctx,
            &message,
            crate::store::models::ChatKind::Group,
            false,
            Some(1),
            false,
            Default::default(),
            Pos2::ZERO,
        );
        assert!(!ui.message_menu.is_open());
    }
}
