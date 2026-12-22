//! 宿主：P0Ui 状态机、打开/关闭弹窗、消息菜单动作归并、模态分派。

use std::collections::{BTreeMap, BTreeSet, HashSet};

use eframe::egui::{self, Pos2};

use crate::store::message::MessageView;
use crate::ui::pages::message::actions::{
    MessageAction, MessageMenuController, MessageMenuRights, MessageSelection, PollOptionMenuRights,
};
use crate::ui::pages::message::poll_dialog::PollDraft;
use crate::ui::pages::message::schedule_dialog::{
    render_manager, render_reschedule, render_schedule, ScheduleDraft, ScheduledManagerEvent,
};

use super::compose::{
    render_checklist, render_contact_picker, render_create, render_location, render_new_chat,
};
use super::dialog::{render_delete, render_pin, render_report};
use super::forward::{close_send_menu, render_forward};
use super::state::{
    ChecklistDraft, ContactPickerDraft, CreateDraft, DeleteDraft, DeleteSenderKey, ForwardDraft,
    ForwardOptions, LocationDraft, NewChatDraft, P0Action, P0Data, P0Dialog, ReportDraft,
};

#[derive(Default)]
pub struct P0Ui {
    pub dialog: Option<P0Dialog>,
    pub selection: MessageSelection,
    pub message_menu: MessageMenuController,
    pub form_submitted: bool,
    /// 投票弹窗要的媒体：App 在文件对话框 / 贴纸面板选完后写在这里，
    /// 下一帧由弹窗自己取走写进草稿（UI 与 App 之间只过这一份交接数据）。
    pub pending_poll_media: Option<(
        crate::data::poll_media::PollMediaTarget,
        crate::data::poll_media::PollMedia,
    )>,
}

fn normalize_ids(ids: Vec<i64>) -> Vec<i64> {
    let mut seen = HashSet::new();
    ids.into_iter().filter(|id| seen.insert(*id)).collect()
}

impl P0Ui {
    pub fn is_open(&self) -> bool {
        self.dialog.is_some() || self.message_menu.is_open()
    }

    pub fn close_dialog(&mut self) {
        self.dialog = None;
        self.form_submitted = false;
        self.message_menu.close();
        close_send_menu();
    }

    pub fn clear_selection(&mut self) {
        self.selection.clear();
    }

    pub fn toggle_selection(&mut self, id: i64) -> bool {
        self.selection.toggle(id)
    }

    pub fn open_new_chat(&mut self) {
        self.message_menu.close();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::NewChat(NewChatDraft::default()));
    }

    pub fn open_new_group(&mut self) {
        self.message_menu.close();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::NewGroup(CreateDraft::default()));
    }

    pub fn open_new_channel(&mut self) {
        self.message_menu.close();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::NewChannel(CreateDraft::default()));
    }

    /// 创建投票弹窗。`chat_id` 在打开时绑定：切会话后草稿仍然发回这个会话。
    pub fn open_poll(&mut self, chat_id: i64) {
        self.message_menu.close();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::Poll {
            chat_id,
            draft: PollDraft::new(),
        });
    }

    /// 名片弹窗（绑定目标会话，见 [P0Ui::open_poll]）。
    pub fn open_contact(&mut self, chat_id: i64) {
        self.message_menu.close();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::ContactPicker {
            chat_id,
            draft: ContactPickerDraft::default(),
        });
    }

    /// 位置弹窗（绑定目标会话，见 [P0Ui::open_poll]）。
    pub fn open_location(&mut self, chat_id: i64) {
        self.message_menu.close();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::LocationPicker {
            chat_id,
            draft: LocationDraft::default(),
        });
    }

    /// 清单弹窗（绑定目标会话，见 [P0Ui::open_poll]）。
    pub fn open_checklist(&mut self, chat_id: i64) {
        self.message_menu.close();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::Checklist {
            chat_id,
            draft: ChecklistDraft::new(),
        });
    }

    pub fn open_schedule(&mut self, now: i64) {
        self.message_menu.close();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::Schedule(ScheduleDraft::new(now)));
    }

    pub fn open_scheduled_manager(&mut self, chat_id: i64) -> P0Action {
        self.message_menu.close();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::ScheduledManager { chat_id });
        P0Action::LoadScheduled { chat_id }
    }

    pub fn open_forward(&mut self, ids: Vec<i64>) {
        self.message_menu.close();
        close_send_menu();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::Forward(ForwardDraft {
            message_ids: normalize_ids(ids),
            share_link: None,
            query: String::new(),
            selected: BTreeSet::new(),
            topics: BTreeMap::new(),
            topic_chat: None,
            topic_last: None,
            comment: String::new(),
        }));
    }

    /// 复用转发选择器分享一条链接（贴纸包等）。
    pub fn open_share_link(&mut self, link: String) {
        self.message_menu.close();
        close_send_menu();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::Forward(ForwardDraft {
            message_ids: Vec::new(),
            share_link: Some(link),
            query: String::new(),
            selected: BTreeSet::new(),
            topics: BTreeMap::new(),
            topic_chat: None,
            topic_last: None,
            comment: String::new(),
        }));
    }

    /// 分享弹窗「发送」右键 →「定时消息」：把同一批目标交给定时表单。
    pub fn open_forward_schedule(
        &mut self,
        chat_ids: Vec<i64>,
        topics: Vec<(i64, crate::store::topics::TopicId)>,
        message_ids: Vec<i64>,
        comment: String,
        options: ForwardOptions,
        now: i64,
    ) {
        self.message_menu.close();
        close_send_menu();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::ShareSchedule {
            draft: ScheduleDraft::new(now),
            chat_ids: normalize_ids(chat_ids),
            topics,
            message_ids: normalize_ids(message_ids),
            comment,
            options,
        });
    }

    pub fn open_delete(&mut self, draft: DeleteDraft) {
        self.message_menu.close();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::Delete(draft));
    }

    /// 示例构建截图钩子：直接切到「只限制权限」面板。
    #[cfg(feature = "demo")]
    pub fn demo_set_delete_restrict(&mut self) {
        if let Some(P0Dialog::Delete(draft)) = self.dialog.as_mut() {
            draft.restrict_mode = true;
            draft.toggle_group_all(super::state::DeleteActionGroup::BanOrRestrict);
        }
    }

    /// 示例构建截图钩子：隐藏附加动作，复现改造前的普通删除弹窗（改前对照）。
    #[cfg(feature = "demo")]
    pub fn demo_set_delete_simple(&mut self) {
        if let Some(P0Dialog::Delete(draft)) = self.dialog.as_mut() {
            draft.admin = None;
        }
    }

    /// 删除弹窗里的 `getCommunityMemberChats` 回包：更新社区封禁提示 / 二次确认数据。
    pub fn set_delete_community_chats(
        &mut self,
        sender: DeleteSenderKey,
        owned_chat_ids: Vec<i64>,
        joined_chat_ids: Vec<i64>,
    ) {
        let Some(P0Dialog::Delete(draft)) = self.dialog.as_mut() else {
            return;
        };
        let Some(admin) = draft.admin.as_mut() else {
            return;
        };
        if admin.senders.len() != 1 || admin.senders[0].key != sender {
            return;
        }
        if let Some(community) = admin.community.as_mut() {
            community.owned_chat_ids = Some(owned_chat_ids);
            community.joined_chat_ids = Some(joined_chat_ids);
        }
    }

    /// 社区成员聊天查询失败 / 超时：记成空列表，避免界面停在“加载中”。
    pub fn fail_delete_community_chats(&mut self, sender: DeleteSenderKey) {
        let Some(P0Dialog::Delete(draft)) = self.dialog.as_mut() else {
            return;
        };
        let Some(admin) = draft.admin.as_mut() else {
            return;
        };
        if admin.senders.len() != 1 || admin.senders[0].key != sender {
            return;
        }
        if let Some(community) = admin.community.as_mut() {
            community.owned_chat_ids = Some(Vec::new());
            community.joined_chat_ids = Some(Vec::new());
        }
    }

    pub fn open_pin(&mut self, id: i64, disable_notification: bool) {
        self.message_menu.close();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::Pin {
            id,
            disable_notification,
        });
    }

    pub fn open_report(&mut self, id: i64) {
        self.message_menu.close();
        self.form_submitted = false;
        self.dialog = Some(P0Dialog::Report(ReportDraft {
            message_id: id,
            ..Default::default()
        }));
    }

    pub fn open_message_menu(
        &mut self,
        ctx: &egui::Context,
        msg: &MessageView,
        kind: crate::store::models::ChatKind,
        pinned: bool,
        chat_id: Option<i64>,
        copy_json: bool,
        rights: MessageMenuRights,
        position: Pos2,
    ) {
        self.message_menu
            .open(ctx, msg, kind, pinned, chat_id, copy_json, rights, position);
    }

    pub fn open_poll_option_menu(
        &mut self,
        ctx: &egui::Context,
        message_id: i64,
        option_index: i32,
        option_id: String,
        option_text: String,
        rights: PollOptionMenuRights,
        position: Pos2,
    ) {
        self.message_menu.open_poll_option(
            ctx,
            message_id,
            option_index,
            option_id,
            option_text,
            rights,
            position,
        );
    }

    fn accept_message_action(&mut self, action: MessageAction, actions: &mut Vec<P0Action>) {
        match action {
            MessageAction::Select(id) => {
                self.selection.toggle(id);
            }
            MessageAction::ClearSelection => self.selection.clear(),
            MessageAction::Forward(ids) => self.open_forward(ids),
            // 删除要先查 getMessageProperties，交给 App 决定弹窗是否显示 revoke 开关。
            MessageAction::Delete(ids) => {
                actions.push(P0Action::Message(MessageAction::Delete(ids)))
            }
            MessageAction::Translate(id) => {
                // 弹窗 / 气泡内附加 / 原位替换由 App 按 settings.translate.mode 决定，
                // 这里只把动作抛给业务层，不能无条件打开翻译弹窗。
                actions.push(P0Action::Translate { id });
            }
            MessageAction::Report(id) => self.open_report(id),
            MessageAction::Pin { id, unpin: true } => actions.push(P0Action::Unpin { id }),
            MessageAction::Pin { id, unpin: false } => self.open_pin(id, false),
            other => actions.push(P0Action::Message(other)),
        }
    }

    fn finish_actions(&mut self, actions: Vec<P0Action>) -> Vec<P0Action> {
        let mut outward = Vec::new();
        for action in actions {
            match action {
                P0Action::OpenNewGroup => self.open_new_group(),
                P0Action::OpenNewChannel => self.open_new_channel(),
                other => outward.push(other),
            }
        }
        outward
    }

    pub fn render(&mut self, ctx: &egui::Context, data: &P0Data<'_>) -> Vec<P0Action> {
        let mut actions = Vec::new();
        if let Some(action) = self.message_menu.show(ctx) {
            self.accept_message_action(action, &mut actions);
        }

        let Some(dialog) = self.dialog.clone() else {
            // 没有选中消息时**不要**建这个 Area：空的 Area 每帧仍会进
            // Area::begin → read_response，egui 在那里会因为「面积变化 / 需要二次布局」
            // 请求重绘——结果是整个 UI 永远 60fps（空转的 CPU 就是这么来的）。
            // 这是全局原因，任何页面都受影响；空闲降帧要生效，必须先把这个请求掐掉。
            if !self.selection.is_empty() {
                let container = data.message_area.unwrap_or_else(|| ctx.viewport_rect());
                let mut toolbar_action = None;
                egui::Area::new(egui::Id::unique("p0_selection_toolbar_host"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(Pos2::ZERO)
                    .show(ctx, |ui| {
                        toolbar_action = crate::ui::pages::message::actions::selection_toolbar(
                            ui,
                            &self.selection,
                            data.messages,
                            container,
                        );
                    });
                if let Some(action) = toolbar_action {
                    self.accept_message_action(action, &mut actions);
                }
            }
            return self.finish_actions(actions);
        };

        let outcome = match dialog {
            P0Dialog::NewChat(mut draft) => {
                let result = render_new_chat(ctx, &mut draft, data, &mut actions);
                self.dialog = Some(P0Dialog::NewChat(draft));
                result
            }
            P0Dialog::NewGroup(mut draft) => {
                let result = render_create(ctx, &mut draft, false, data, &mut actions);
                self.dialog = Some(P0Dialog::NewGroup(draft));
                result
            }
            P0Dialog::NewChannel(mut draft) => {
                let result = render_create(ctx, &mut draft, true, data, &mut actions);
                self.dialog = Some(P0Dialog::NewChannel(draft));
                result
            }
            P0Dialog::Poll { chat_id, mut draft } => {
                // 目标会话用弹窗绑定的 chat_id（不是 data.selected_chat）：切会话不漂移。
                let result = crate::ui::pages::message::poll_dialog::render(
                    ctx,
                    chat_id,
                    &mut draft,
                    data,
                    &mut self.form_submitted,
                    &mut self.pending_poll_media,
                    &mut actions,
                );
                self.dialog = Some(P0Dialog::Poll { chat_id, draft });
                result
            }
            P0Dialog::ContactPicker { chat_id, mut draft } => {
                let result = render_contact_picker(ctx, chat_id, &mut draft, data, &mut actions);
                self.dialog = Some(P0Dialog::ContactPicker { chat_id, draft });
                result
            }
            P0Dialog::LocationPicker { chat_id, mut draft } => {
                let result = render_location(ctx, chat_id, &mut draft, data, &mut actions);
                self.dialog = Some(P0Dialog::LocationPicker { chat_id, draft });
                result
            }
            P0Dialog::Checklist { chat_id, mut draft } => {
                let result = render_checklist(ctx, chat_id, &mut draft, data, &mut actions);
                self.dialog = Some(P0Dialog::Checklist { chat_id, draft });
                result
            }
            P0Dialog::Schedule(mut draft) => {
                let result = render_schedule(ctx, &mut draft, data, &mut actions);
                self.dialog = Some(P0Dialog::Schedule(draft));
                result
            }
            P0Dialog::ScheduledManager { chat_id } => {
                let (result, event) = render_manager(
                    ctx,
                    chat_id,
                    data.scheduled,
                    data.scheduled_loading,
                    data,
                    &mut actions,
                );
                if let Some(ScheduledManagerEvent::Reschedule(message)) = event {
                    self.dialog = Some(P0Dialog::Reschedule {
                        chat_id,
                        message_id: message.id,
                        draft: ScheduleDraft::from_timestamp(
                            message.send_at.unwrap_or(data.now.saturating_add(600)),
                        ),
                    });
                }
                result
            }
            P0Dialog::Reschedule {
                chat_id,
                message_id,
                mut draft,
            } => {
                let result =
                    render_reschedule(ctx, &mut draft, chat_id, message_id, data, &mut actions);
                self.dialog = Some(P0Dialog::Reschedule {
                    chat_id,
                    message_id,
                    draft,
                });
                result
            }
            P0Dialog::Forward(mut draft) => {
                let result = render_forward(ctx, &mut draft, data, &mut actions);
                self.dialog = Some(P0Dialog::Forward(draft));
                result
            }
            P0Dialog::ShareSchedule {
                mut draft,
                chat_ids,
                topics,
                message_ids,
                comment,
                options,
            } => {
                let share = crate::ui::pages::message::schedule_dialog::ShareForward {
                    chat_ids: chat_ids.clone(),
                    topics: topics.clone(),
                    message_ids: message_ids.clone(),
                    comment: comment.clone(),
                    options: options.clone(),
                };
                let result = crate::ui::pages::message::schedule_dialog::render_share_schedule(
                    ctx,
                    &mut draft,
                    data,
                    &share,
                    &mut actions,
                );
                self.dialog = Some(P0Dialog::ShareSchedule {
                    draft,
                    chat_ids,
                    topics,
                    message_ids,
                    comment,
                    options,
                });
                result
            }
            P0Dialog::Delete(mut draft) => {
                let result = render_delete(ctx, &mut draft, data, &mut actions);
                self.dialog = Some(P0Dialog::Delete(draft));
                result
            }
            P0Dialog::Pin {
                id,
                mut disable_notification,
            } => {
                let result = render_pin(ctx, id, &mut disable_notification, data, &mut actions);
                self.dialog = Some(P0Dialog::Pin {
                    id,
                    disable_notification,
                });
                result
            }
            P0Dialog::Report(mut draft) => {
                let result = render_report(
                    ctx,
                    &mut draft,
                    data,
                    &mut self.form_submitted,
                    &mut actions,
                );
                self.dialog = Some(P0Dialog::Report(draft));
                result
            }
        };

        if outcome.closed {
            self.close_dialog();
            actions.push(P0Action::Close);
        }
        self.finish_actions(actions)
    }
}
