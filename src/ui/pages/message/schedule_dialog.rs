//! P0 定时发送、定时消息管理与改期。只输出动作枚举。

use std::cell::RefCell;

use eframe::egui::{self, FontId, Margin, Stroke, Ui, Vec2};

use crate::theme;
use crate::ui::components::settings_kit::{self, ModalChoice, ModalOutcome};
use crate::ui::components::widgets;
use crate::ui::overlays::p0::{P0Action, P0Data};

pub const MAX_DAYS: i64 = 367;
pub const MIN_LEAD_SECONDS: i64 = 30;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleRequest {
    SendWhenOnline { silent: bool },
    SendAt { unix_time: i64, silent: bool },
}

impl ScheduleRequest {
    /// 这个定时请求是否要求静默发送。
    pub fn silent(&self) -> bool {
        match self {
            Self::SendWhenOnline { silent } | Self::SendAt { silent, .. } => *silent,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleDraft {
    pub send_when_online: bool,
    pub unix_time: i64,
    pub date: String,
    pub time: String,
    pub silent: bool,
}

impl Default for ScheduleDraft {
    fn default() -> Self {
        Self::new(0)
    }
}

impl ScheduleDraft {
    pub fn new(now: i64) -> Self {
        let at = now.saturating_add(600);
        Self::from_timestamp(at)
    }

    pub fn from_timestamp(unix_time: i64) -> Self {
        Self {
            send_when_online: false,
            unix_time,
            date: date_value(unix_time),
            time: time_value(unix_time),
            silent: false,
        }
    }

    pub fn set_date(&mut self, date: String) {
        self.date = date;
        self.send_when_online = false;
        self.unix_time = parse_local(&self.date, &self.time).unwrap_or(0);
    }

    pub fn set_time(&mut self, time: String) {
        self.time = time;
        self.send_when_online = false;
        self.unix_time = parse_local(&self.date, &self.time).unwrap_or(0);
    }

    pub fn set_timestamp(&mut self, unix_time: i64) {
        self.unix_time = unix_time;
        self.date = date_value(unix_time);
        self.time = time_value(unix_time);
        self.send_when_online = false;
    }

    pub fn request(&self) -> ScheduleRequest {
        if self.send_when_online {
            ScheduleRequest::SendWhenOnline {
                silent: self.silent,
            }
        } else {
            ScheduleRequest::SendAt {
                unix_time: self.unix_time,
                silent: self.silent,
            }
        }
    }

    pub fn is_valid(&self, now: i64) -> bool {
        self.send_when_online || valid_time(self.unix_time, now)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScheduledMessageView {
    pub id: i64,
    pub preview: String,
    pub send_at: Option<i64>,
    pub send_when_online: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduledManagerEvent {
    Reschedule(ScheduledMessageView),
}

// 日期 / 本地时间换算统一放在 `data::calendar`（日期选择器组件也用它），这里只做转发，
// 保持既有的 `schedule_dialog::local_parts` 等调用点不变。
pub use crate::data::calendar::{date_value, local_parts, parse_local, time_value};

pub fn valid_time(unix: i64, now: i64) -> bool {
    unix > now.saturating_add(MIN_LEAD_SECONDS) && unix <= now.saturating_add(MAX_DAYS * 86_400)
}

pub fn sort_scheduled(messages: &mut [ScheduledMessageView]) {
    messages.sort_by_key(|message| {
        if message.send_when_online {
            i64::MAX
        } else {
            message.send_at.unwrap_or(i64::MAX)
        }
    });
}

fn label(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 18.0),
        eframe::egui::Sense::hover(),
    );
    widgets::text(ui, rect.min, text, 12.0, theme::text_muted());
}

fn editor(ui: &mut Ui, id: &str, value: &mut String, date: bool, width: f32) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .fill(theme::composer_surface())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            // 同 p0::text_field：扣掉 Frame 的左右内边距，避免把模态卡片撑宽。
            ui.set_width((width - 22.0).max(60.0));
            let limit = if date { 10 } else { 5 };
            if ui
                .add(
                    egui::TextEdit::singleline(value)
                        .id_salt(id)
                        .hint_text(if date { "YYYY-MM-DD" } else { "HH:MM" })
                        .font(FontId::proportional(14.0))
                        .text_color(theme::text_primary())
                        .desired_width((width - 42.0).max(60.0)),
                )
                .changed()
            {
                if value.chars().count() > limit {
                    *value = value.chars().take(limit).collect();
                }
                changed = true;
            }
        });
    changed
}

fn preset(ui: &mut Ui, text: &str, at: i64, draft: &mut ScheduleDraft) {
    if settings_kit::small_button(ui, text, false) {
        draft.set_timestamp(at);
    }
}

#[derive(Clone, Copy)]
enum FormMode {
    Schedule,
    Reschedule {
        chat_id: i64,
        message_id: i64,
    },
    /// 分享弹窗点「定时消息」：把同一批转发定时发到选中的会话。
    Share,
}

/// 分享弹窗带过来的转发目标（定时发送时使用）。
pub struct ShareForward {
    pub chat_ids: Vec<i64>,
    pub message_ids: Vec<i64>,
    pub comment: String,
    pub options: crate::ui::overlays::p0::ForwardOptions,
}

fn render_form(
    ctx: &egui::Context,
    draft: &mut ScheduleDraft,
    now: i64,
    mode: FormMode,
    share: Option<&ShareForward>,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    let chat_id = match mode {
        FormMode::Schedule => data.selected_chat,
        FormMode::Reschedule { chat_id, .. } => Some(chat_id),
        FormMode::Share => None,
    };
    let _ = data;
    let draft_ref = draft;
    let draft = RefCell::new(std::mem::take(draft_ref));
    let mut actions_out = RefCell::new(Vec::new());
    let id = match mode {
        FormMode::Schedule => "p0-schedule-dialog",
        FormMode::Reschedule { .. } => "p0-reschedule-dialog",
        FormMode::Share => "p0-share-schedule-dialog",
    };
    let title = match mode {
        FormMode::Schedule => "定时发送",
        FormMode::Reschedule { .. } => "重新定时",
        FormMode::Share => "定时发送",
    };
    // 弹窗标题在 modal 里自绘，先翻译再传进去（与其它弹窗一致）。
    let title = crate::i18n::tr_own(title);
    let outcome = settings_kit::modal_dialog(
        ctx,
        id,
        &title,
        512.0,
        |ui| {
            let mut draft = draft.borrow_mut();
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 14.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                preset(&mut *ui, "30 分钟后", now.saturating_add(1800), &mut draft);
                preset(&mut *ui, "1 小时后", now.saturating_add(3600), &mut draft);
                preset(&mut *ui, "1 天后", now.saturating_add(86_400), &mut draft);
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let total = ui.available_width();
                let date_w = (total - 12.0) * 0.68;
                let time_w = total - 12.0 - date_w;
                ui.vertical(|ui| {
                    label(&mut *ui, "日期");
                    if editor(&mut *ui, "schedule-date", &mut draft.date, true, date_w) {
                        let value = draft.date.clone();
                        draft.set_date(value);
                    }
                });
                ui.vertical(|ui| {
                    label(&mut *ui, "时间");
                    if editor(&mut *ui, "schedule-time", &mut draft.time, false, time_w) {
                        let value = draft.time.clone();
                        draft.set_time(value);
                    }
                });
            });
            let valid = draft.is_valid(now);
            let preview = if draft.send_when_online {
                crate::i18n::tr_text("上线时发送")
            } else if draft.unix_time > 0 {
                crate::i18n::tr_text("定时发送：{} {}")
                    .replacen("{}", &draft.date, 1)
                    .replacen("{}", &draft.time, 1)
            } else {
                crate::i18n::tr_text("定时发送：—")
            };
            widgets::text(ui, ui.cursor().min, &preview, 12.0, theme::text_muted());
            ui.add_space(18.0);
            if !valid {
                ui.label(
                    egui::RichText::new(crate::i18n::tr_own(
                        "时间必须晚于现在 30 秒，且在 367 天内",
                    ))
                    .size(12.0)
                    .color(theme::error()),
                );
            }
            if chat_id.is_none() && !matches!(mode, FormMode::Share) {
                ui.label(
                    egui::RichText::new(crate::i18n::tr_own("请先选择会话"))
                        .size(12.0)
                        .color(theme::error()),
                );
            }
            let _ = settings_kit::switch_card(
                &mut *ui,
                "静默发送",
                "发送时不发出通知",
                &mut draft.silent,
                Vec2::new(40.0, 24.0),
            );
        },
        Some(|ui: &mut Ui| -> ModalChoice {
            let draft = draft.borrow();
            let mut submitted = false;
            if settings_kit::button(
                &mut *ui,
                &crate::i18n::tr_own(match mode {
                    FormMode::Reschedule { .. } => "重新定时",
                    _ => "定时发送",
                }),
                true,
            ) {
                if draft.is_valid(now) {
                    let request = draft.request();
                    submitted =
                        push_schedule_action(&mut actions_out, mode, chat_id, share, request);
                }
            }
            if settings_kit::button(&mut *ui, &crate::i18n::tr_own("上线时发送"), false) {
                let request = ScheduleRequest::SendWhenOnline {
                    silent: draft.silent,
                };
                submitted = push_schedule_action(&mut actions_out, mode, chat_id, share, request);
            }
            if submitted {
                ModalChoice::Close
            } else if settings_kit::button(&mut *ui, &crate::i18n::tr_own("取消"), false) {
                ModalChoice::Close
            } else {
                ModalChoice::None
            }
        }),
    );
    *draft_ref = draft.into_inner();
    actions.extend(actions_out.into_inner());
    outcome
}

pub fn render_schedule(
    ctx: &egui::Context,
    draft: &mut ScheduleDraft,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    render_form(
        ctx,
        draft,
        data.now,
        FormMode::Schedule,
        None,
        data,
        actions,
    )
}

pub fn render_reschedule(
    ctx: &egui::Context,
    draft: &mut ScheduleDraft,
    chat_id: i64,
    message_id: i64,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    render_form(
        ctx,
        draft,
        data.now,
        FormMode::Reschedule {
            chat_id,
            message_id,
        },
        None,
        data,
        actions,
    )
}

/// 分享弹窗的「定时消息」：把同一批转发按选定时间发到所有已选会话。
pub fn render_share_schedule(
    ctx: &egui::Context,
    draft: &mut ScheduleDraft,
    data: &P0Data<'_>,
    share: &ShareForward,
    actions: &mut Vec<P0Action>,
) -> ModalOutcome {
    render_form(
        ctx,
        draft,
        data.now,
        FormMode::Share,
        Some(share),
        data,
        actions,
    )
}

/// 把定时表单的提交结果映射成动作：普通定时 / 改期 / 分享定时。
fn push_schedule_action(
    actions: &mut RefCell<Vec<P0Action>>,
    mode: FormMode,
    chat_id: Option<i64>,
    share: Option<&ShareForward>,
    request: ScheduleRequest,
) -> bool {
    match mode {
        FormMode::Schedule => {
            let Some(chat_id) = chat_id else {
                return false;
            };
            actions
                .borrow_mut()
                .push(P0Action::SetSchedule { chat_id, request });
        }
        FormMode::Reschedule {
            chat_id,
            message_id,
        } => {
            actions.borrow_mut().push(P0Action::ScheduledReschedule {
                chat_id,
                message_id,
                request,
            });
        }
        FormMode::Share => {
            let Some(share) = share else {
                return false;
            };
            actions.borrow_mut().push(P0Action::ShareScheduled {
                chat_ids: share.chat_ids.clone(),
                message_ids: share.message_ids.clone(),
                comment: share.comment.clone(),
                options: share.options.clone(),
                request,
            });
        }
    }
    true
}

pub fn render_manager(
    ctx: &egui::Context,
    chat_id: i64,
    messages: &[ScheduledMessageView],
    loading: bool,
    data: &P0Data<'_>,
    actions: &mut Vec<P0Action>,
) -> (ModalOutcome, Option<ScheduledManagerEvent>) {
    let _ = data;
    let actions_out = RefCell::new(Vec::new());
    let event_out = RefCell::new(None);
    let mut sorted = messages.to_vec();
    sort_scheduled(&mut sorted);
    let outcome = settings_kit::modal_dialog(
        ctx,
        "scheduled-messages-dialog",
        "定时消息",
        512.0,
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 8.0);
            if sorted.is_empty() {
                let text = if loading {
                    "加载中…"
                } else {
                    "暂无定时消息"
                };
                ui.label(
                    egui::RichText::new(crate::i18n::tr_own(text))
                        .size(13.0)
                        .color(theme::text_muted()),
                );
            }
            for message in &sorted {
                ui.push_id(message.id, |ui| {
                    egui::Frame::new()
                        .fill(theme::composer_surface())
                        .stroke(Stroke::new(1.0, theme::divider()))
                        .corner_radius(egui::CornerRadius::same(12))
                        .inner_margin(Margin::same(12))
                        .show(&mut *ui, |ui| {
                            ui.set_width(ui.available_width());
                            let when = if message.send_when_online {
                                crate::i18n::tr_text("上线时发送")
                            } else if let Some(at) = message.send_at {
                                format!("{} {}", date_value(at), time_value(at))
                            } else {
                                crate::i18n::tr_text("时间未知")
                            };
                            widgets::text(ui, ui.cursor().min, &when, 11.0, theme::brand());
                            ui.add_space(20.0);
                            let preview = if message.preview.trim().is_empty() {
                                "[消息]"
                            } else {
                                message.preview.as_str()
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(crate::i18n::tr_own(preview))
                                        .size(14.0)
                                        .color(theme::text_primary()),
                                )
                                .wrap(),
                            );
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if settings_kit::small_button(&mut *ui, "立即发送", false) {
                                    actions_out.borrow_mut().push(P0Action::ScheduledSendNow {
                                        chat_id,
                                        message_id: message.id,
                                    });
                                }
                                if settings_kit::small_button(&mut *ui, "改期", false) {
                                    *event_out.borrow_mut() =
                                        Some(ScheduledManagerEvent::Reschedule(message.clone()));
                                }
                                if settings_kit::small_button(&mut *ui, "删除", false) {
                                    actions_out.borrow_mut().push(P0Action::ScheduledDelete {
                                        chat_id,
                                        message_id: message.id,
                                    });
                                }
                            });
                        });
                });
            }
        },
        None::<fn(&mut Ui) -> ModalChoice>,
    );
    actions.extend(actions_out.into_inner());
    (outcome, event_out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_schedule_defaults_to_ten_minutes_ahead() {
        let now = 1_700_000_000;
        let draft = ScheduleDraft::new(now);
        assert_eq!(draft.unix_time, now + 600);
        assert!(draft.is_valid(now));
        assert!(!draft.send_when_online && !draft.silent);
    }

    #[test]
    fn local_date_parser_rejects_invalid_calendar_values() {
        assert!(parse_local("2024-02-29", "12:30").is_some());
        assert!(parse_local("2023-02-29", "12:30").is_none());
        assert!(parse_local("2024-13-01", "12:30").is_none());
        assert!(parse_local("2024-01-01", "24:00").is_none());
        assert!(parse_local("2024-1-1", "12:30").is_some());
    }

    #[test]
    fn valid_time_enforces_reference_window() {
        let now = 1_700_000_000;
        assert!(!valid_time(now + 30, now));
        assert!(valid_time(now + 31, now));
        assert!(valid_time(now + MAX_DAYS * 86_400, now));
        assert!(!valid_time(now + MAX_DAYS * 86_400 + 1, now));
    }

    #[test]
    fn editing_raw_fields_recomputes_unix_time() {
        let mut draft = ScheduleDraft::new(1_700_000_000);
        let expected = parse_local("2025-01-02", "08:09").unwrap();
        draft.set_date("2025-01-02".into());
        draft.set_time("08:09".into());
        assert_eq!(draft.unix_time, expected);
        draft.set_time("bad".into());
        assert_eq!(draft.unix_time, 0);
    }

    #[test]
    fn request_distinguishes_online_and_timestamp() {
        let mut draft = ScheduleDraft::new(1000);
        draft.silent = true;
        assert_eq!(
            draft.request(),
            ScheduleRequest::SendAt {
                unix_time: 1600,
                silent: true
            }
        );
        draft.send_when_online = true;
        assert_eq!(
            draft.request(),
            ScheduleRequest::SendWhenOnline { silent: true }
        );
    }

    #[test]
    fn scheduled_manager_sorts_earliest_first_and_online_last() {
        let mut messages = vec![
            ScheduledMessageView {
                id: 3,
                send_when_online: true,
                ..Default::default()
            },
            ScheduledMessageView {
                id: 2,
                send_at: Some(200),
                ..Default::default()
            },
            ScheduledMessageView {
                id: 1,
                send_at: Some(100),
                ..Default::default()
            },
        ];
        sort_scheduled(&mut messages);
        assert_eq!(
            messages
                .iter()
                .map(|message| message.id)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn online_schedule_is_valid_without_a_future_timestamp() {
        let mut draft = ScheduleDraft::new(1_700_000_000);
        draft.send_when_online = true;
        draft.unix_time = 0;
        assert!(draft.is_valid(1_700_000_000));
        assert_eq!(
            draft.request(),
            ScheduleRequest::SendWhenOnline { silent: false }
        );
    }

    #[test]
    fn editing_date_or_time_leaves_online_mode() {
        let mut draft = ScheduleDraft::new(1_700_000_000);
        draft.send_when_online = true;
        draft.set_date("2025-01-02".into());
        assert!(!draft.send_when_online);
        draft.send_when_online = true;
        draft.set_time("08:09".into());
        assert!(!draft.send_when_online);
    }

    #[test]
    fn online_scheduled_messages_sort_last_even_with_stale_timestamp() {
        let mut messages = vec![
            ScheduledMessageView {
                id: 3,
                send_at: Some(1),
                send_when_online: true,
                ..Default::default()
            },
            ScheduledMessageView {
                id: 2,
                send_at: Some(200),
                ..Default::default()
            },
            ScheduledMessageView {
                id: 1,
                send_at: Some(100),
                ..Default::default()
            },
        ];
        sort_scheduled(&mut messages);
        assert_eq!(
            messages
                .iter()
                .map(|message| message.id)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }
}
