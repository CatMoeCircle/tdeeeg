//! 会话举报弹窗（reportChat 选项流）。
//!
//! 与「消息举报」（`overlays::p0` 的 ReportDraft）不是同一件事：
//! - 消息举报走 `reportChat(option_id = chatReportReason 枚举名)`，一次请求就完；
//! - 会话举报以 `option_id = ""` 起手，服务端按 `reportChatResult*` 逐步要求
//!   「选选项 → 补文字 → 选消息」，必须循环重发直到 `reportChatResultOk`。
//!   选项 id 是服务端下发的不透明二进制（JSON 里常见 base64 串），本模块只搬运不解释。
//!
//! 分层：状态与绘制在 UI 层，请求由 App 发出（`app::report`）。回包由 App 写回
//! [ReportChatState]，UI 只按状态渲染、按动作上报。

use super::state::{ProfileOutcome, ProfileUiAction};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit;
use crate::ui::components::widgets;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Ui, Vec2};

/// 服务端下发的一个举报原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportChatOption {
    /// `reportOption.id`：不透明，原样回传。
    pub id: String,
    /// `reportOption.text`：服务端本地化好的文案，直接显示。
    pub text: String,
}

/// 一次会话举报的推进状态。
///
/// 形状对应 TDLib 的 `reportChatResult*`：每一轮的输入都来自上一轮回包，
/// 所以状态就是「服务端问到哪一步了」。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReportChatState {
    /// 被举报的会话。
    pub chat_id: i64,
    /// `reportChatResultOptionRequired.title`（起手阶段为空）。
    pub title: String,
    /// 可选原因（空 = 还没到选项阶段）。
    pub options: Vec<ReportChatOption>,
    /// 当前选中的选项下标。
    pub selected: Option<usize>,
    /// 服务端要求补文字时回传的 option_id（下一轮要原样带上）。
    pub text_option_id: Option<String>,
    /// 文字是否可跳过（`is_optional`）。
    pub text_optional: bool,
    /// 用户输入的补充说明。
    pub comment: String,
    /// 正在等回包：按钮显示进行中且禁止重复提交（V3）。
    pub pending: bool,
    /// 失败原因：留在弹窗里，不关窗。
    pub error: Option<String>,
}

impl ReportChatState {
    /// 起手：还没拿到选项，也没提交过。
    pub(crate) fn new(chat_id: i64) -> Self {
        Self {
            chat_id,
            ..Default::default()
        }
    }

    /// 已挂上某个会话（0 = 没打开）。
    pub(crate) fn is_open(&self) -> bool {
        self.chat_id != 0
    }

    /// 服务端明确要求补文字。
    pub(crate) fn needs_text(&self) -> bool {
        self.text_option_id.is_some()
    }

    /// 当前可以提交：等回包时不行；要求文字且不可跳过时文字不能为空。
    pub(crate) fn can_submit(&self) -> bool {
        if self.pending {
            return false;
        }
        if self.needs_text() {
            return self.text_optional || !self.comment.trim().is_empty();
        }
        self.selected.is_some()
    }

    /// 本次重发要带的 option_id：文字阶段优先服务端回传的，其次用户选中的，
    /// 都没有就返回空串（= 起手）。
    pub(crate) fn option_id(&self) -> String {
        if let Some(id) = &self.text_option_id {
            return id.clone();
        }
        self.selected
            .and_then(|index| self.options.get(index))
            .map(|option| option.id.clone())
            .unwrap_or_default()
    }
}

/// 绘制举报弹窗；动作通过 [ProfileOutcome] 交给 App。
pub(super) fn report_chat_dialog(
    ctx: &egui::Context,
    data: &crate::store::profile::ProfileData,
    state: &mut ReportChatState,
    out: &mut ProfileOutcome,
) {
    if !state.is_open() {
        // 没有会话就没有可举报的对象：直接收起，不画空弹窗。
        out.push(ProfileUiAction::CloseReportChat);
        return;
    }
    // key：标题 Report2、主按钮 Report2Send。
    let title = crate::i18n::tr("Report2", "举报");
    let submit_label = if state.pending {
        crate::i18n::tr_own("提交中…")
    } else {
        crate::i18n::tr("Report2Send", "发送举报")
    };
    let cancel_label = crate::i18n::tr("Cancel", "取消");
    let can_submit = state.can_submit();
    let heading = if state.title.is_empty() {
        crate::i18n::tr_own("请选择举报原因")
    } else {
        state.title.clone()
    };
    let needs_text = state.needs_text();
    let text_optional = state.text_optional;
    let error = state.error.clone();
    let options: Vec<(String, bool)> = state
        .options
        .iter()
        .enumerate()
        .map(|(index, option)| (option.text.clone(), state.selected == Some(index)))
        .collect();
    let picked = std::cell::Cell::new(state.selected);
    let mut submit = false;
    let mut cancel = false;
    let result = settings_kit::modal_dialog(
        ctx,
        "profile-report-chat",
        &title,
        448.0,
        |ui: &mut Ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 6.0);
            paragraph(ui, &heading, 13.0, theme::text_muted());
            if !options.is_empty() {
                ui.add_space(4.0);
                for (index, (text, selected)) in options.iter().enumerate() {
                    if choice_row(ui, text, *selected) {
                        picked.set(Some(index));
                    }
                }
            }
            if needs_text {
                ui.add_space(8.0);
                // 语言包文案按会话类型分支：
                // 私聊 / 群 / 频道各一条，取不到类型退到通用那句。
                let label = if text_optional {
                    crate::i18n::tr("Report2CommentOptional", "补充说明（可跳过）")
                } else {
                    crate::i18n::tr("Report2Comment", "补充说明")
                };
                paragraph(ui, &label, 12.0, theme::text_faint());
                let hint = match data.kind {
                    crate::store::profile::ProfileKind::User
                    | crate::store::profile::ProfileKind::Bot => crate::i18n::tr(
                        "Report2CommentInfoUser",
                        "请说明这位用户有什么问题，帮助我们改进。",
                    ),
                    crate::store::profile::ProfileKind::Channel => crate::i18n::tr(
                        "Report2CommentInfoChannel",
                        "请说明这个频道有什么问题，帮助我们改进。",
                    ),
                    crate::store::profile::ProfileKind::Group => crate::i18n::tr(
                        "Report2CommentInfoGroup",
                        "请说明这个群组有什么问题，帮助我们改进。",
                    ),
                    _ => crate::i18n::tr(
                        "Report2CommentInfo",
                        "请说明这条内容有什么问题，帮助我们改进。",
                    ),
                };
                paragraph(ui, &hint, 11.5, theme::text_faint());
                comment_field(ui, state);
            }
            if let Some(error) = &error {
                ui.add_space(6.0);
                paragraph(ui, error, 12.0, theme::error());
            }
        },
        Some(|ui: &mut Ui| -> settings_kit::ModalChoice {
            if settings_kit::button_enabled(ui, &submit_label, true, can_submit) {
                submit = true;
            }
            if settings_kit::button(ui, &cancel_label, false) {
                cancel = true;
            }
            settings_kit::ModalChoice::None
        }),
    );
    if let Some(index) = picked.get() {
        state.selected = Some(index);
    }
    if result.closed || cancel {
        out.push(ProfileUiAction::CloseReportChat);
        return;
    }
    if submit {
        out.push(ProfileUiAction::SubmitReportChat);
    }
}

/// 单行可选原因。悬停/选中底色与行同圆角（V6）。
fn choice_row(ui: &mut Ui, text: &str, selected: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 10.0, theme::brand_soft());
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 10.0, theme::list_hover());
    }
    if selected {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                Pos2::new(rect.right() - 20.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::brand(),
        );
    }
    widgets::text(
        ui,
        Pos2::new(rect.left() + 12.0, rect.center().y - 8.0),
        text,
        13.5,
        theme::text_primary(),
    );
    response.clicked()
}

/// 补充说明输入框：字数上限按 TDLib 的 1024 限制（reportChat text 0-1024）。
fn comment_field(ui: &mut Ui, state: &mut ReportChatState) {
    ui.add(
        egui::TextEdit::multiline(&mut state.comment)
            .hint_text(crate::i18n::tr_own("补充说明"))
            .desired_rows(3)
            .char_limit(1024)
            .desired_width(f32::INFINITY),
    );
}

/// 自动换行的说明段（本仓库惯例：每页各一份，kit 里没有 paragraph）。
fn paragraph(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let text = crate::i18n::tr_own(text);
    ui.add(egui::Label::new(egui::RichText::new(text).size(size).color(color)).wrap());
    ui.add_space(2.0);
}

#[cfg(test)]
mod tests {
    use super::{ReportChatOption, ReportChatState};

    #[test]
    fn option_id_prefers_text_stage_then_selection() {
        let mut state = ReportChatState {
            chat_id: 7,
            options: vec![
                ReportChatOption {
                    id: "a".to_owned(),
                    text: "A".to_owned(),
                },
                ReportChatOption {
                    id: "b".to_owned(),
                    text: "B".to_owned(),
                },
            ],
            selected: Some(1),
            ..Default::default()
        };
        assert_eq!(state.option_id(), "b");
        state.text_option_id = Some("c".to_owned());
        assert_eq!(state.option_id(), "c");
    }

    #[test]
    fn can_submit_respects_pending_and_text_requirement() {
        let mut state = ReportChatState::new(1);
        assert!(!state.can_submit(), "起手阶段没有选项不能提交");
        state.options = vec![ReportChatOption {
            id: "a".to_owned(),
            text: "A".to_owned(),
        }];
        state.selected = Some(0);
        assert!(state.can_submit());
        state.pending = true;
        assert!(!state.can_submit(), "等回包时不能重复提交");
        state.pending = false;
        state.text_option_id = Some("a".to_owned());
        state.text_optional = false;
        assert!(!state.can_submit(), "必填文字没填不能提交");
        state.comment = "细节".to_owned();
        assert!(state.can_submit());
        state.comment.clear();
        state.text_optional = true;
        assert!(state.can_submit(), "可跳过的文字空着也能提交");
    }
}
