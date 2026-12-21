//! 投票（messagePoll）：问题 + 描述 + 选择界面 / 结果界面 + 底部票数栏。
//!
//! 两个界面按「是否该显示结果」切换（`showResults`）：
//!
//! - **选择界面**（未结束、自己没投票，或点了「重新投票」）：
//!   每行左侧 18pt 勾选框（单选圆形 / 多选 rounded-[5px]，选中 bg-blue-500 + 白勾，
//!   未选中 border-2 灰框），右侧 text-sm 选项文字，行 hover 淡底；
//!   底部整宽 rounded-lg 蓝按钮「投票」，不可提交时 opacity-40。
//! - **结果界面**（已关闭 / 自己已投票）：左列「百分比%（text-xs 灰）+ 自己选的
//!   CheckCircle 14pt 蓝」，右列选项文字 + 下方 mt-1 h-1.5 圆角全宽进度条
//!   （轨道灰、填充链接蓝）；**行内不再写「N 票」**，票数只在底部出现。
//! - 底部 mt-2.5、text-[11px] 灰字：左「共 N 票 / 暂无投票」，右「重新投票」
//!   （仅 hasVoted && allow_revoting && canVote && 结果可见时）。
//!
//! 颜色一律走 `theme::link()`（固定 #168ACD，不跟用户主题色漂移）与 `theme::text_*`；
//! 进度条入场动画 250ms 保留，纯视觉状态存 ctx.data，不涉及 IO。
//!
//! 契约见 ui/message/mod.rs 模块文档：命中本部件负责的类型时绘制并返回 true，
//! 否则不绘制任何东西、返回 false。

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, Vec2,
};

use crate::store::message::{
    FileItem, MessageContent, MessageView, PollMediaItem, PollMediaKind, PollMsg, PollOption,
    PollVoter, StickerItem, TextEntity,
};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::{avatars, rich_text};

/// 卡片固定宽度（内容驱动）：min-w-50 = 200px，桌面消息区取 320
/// 只有 available 更小时才收缩，不用 available 铺满（否则气泡会被撑宽）。
const POLL_W: f32 = 320.0;
/// 选择界面行的左右内边距。
const ROW_PAD_X: f32 = 4.0;
/// 选择界面行的上下内边距。
const ROW_PAD_Y: f32 = 8.0;
/// 选择界面行之间。
const OPTION_GAP_SELECT: f32 = 4.0;
/// 结果界面行之间。
const OPTION_GAP_RESULT: f32 = 10.0;
/// 勾选框边长。
const CHECKBOX: f32 = 18.0;
/// 勾选框里的白勾。
const CHECK_ICON: f32 = 12.0;
/// 勾选框与选项文字的间距。
const CHECKBOX_GAP: f32 = 8.0;
/// 选项文字字号与行高（`leading-5` = 20pt）。
const OPTION_TEXT_SIZE: f32 = 14.0;
const OPTION_LINE_H: f32 = 20.0;
/// 结果界面左列的对勾标记边长。
const MARK: f32 = 14.0;
/// 结果界面百分比字号。
const PERCENT_SIZE: f32 = 12.0;
/// 进度条高度与上方间距（`mt-1` = 4pt）。
const BAR_H: f32 = 6.0;
const BAR_GAP: f32 = 4.0;
/// 投票按钮的上下内边距、圆角（`rounded-lg` = 8pt）。
const BUTTON_PAD_Y: f32 = 6.0;
const BUTTON_RADIUS: u8 = 8;
/// 投票按钮上边距。
const BUTTON_MT: f32 = 8.0;
/// 不可投票原因文案上边距。
const RESTRICTION_MT: f32 = 6.0;
/// 底部栏上边距与字号（`text-[11px]`）。
const BOTTOM_MT: f32 = 10.0;
const BOTTOM_SIZE: f32 = 11.0;
/// 进度条宽度动画时长（秒）。
const BAR_ANIM_SECS: f64 = 0.25;
/// 多条选项逐条错开的启动延迟（秒），整体仍在 300ms 内收完。
const BAR_STAGGER_SECS: f64 = 0.04;
/// 顶部媒体的高度上限（对齐单条媒体气泡的 340）。
///
/// 这个值只是「盒子」的上限，**不是裁切窗口**：盒子按原图宽高比 contain 进来，
/// 高度触顶时宽度会一起收窄（见 [`poll_media_size`]）。180 会裁掉
/// 1148×1080 这类接近正方形视频的约 40% 画面。
const POLL_MEDIA_MAX_H: f32 = 340.0;
/// 选项右侧缩略图边长。
const POLL_THUMB: f32 = 48.0;
/// 选项缩略图圆角百分比。
const POLL_THUMB_RADIUS: u8 = 14;
/// 结果行里重叠展示的最近投票者头像边长。
const VOTER_AVATAR: f32 = 16.0;

pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    let MessageContent::Poll(poll) = &msg.content else {
        return false;
    };
    // 自己发的消息气泡继承 right_to_left 布局，这里强制自上而下左对齐，
    // 否则问题 / 选项 / 底部会被排成一行。
    let _ = ui.scope_builder(
        UiBuilder::new().layout(Layout::top_down(Align::Min)),
        |ui| {
            // 关闭默认 item_spacing，行列间距全部用固定 pt（避免继承 6pt 的全局间距把卡片撑松）。
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let width = ui.available_width().min(POLL_W);
            ui.set_width(width);
            poll_body(ui, msg.id, poll, width);
        },
    );
    true
}

fn poll_body(ui: &mut Ui, msg_id: i64, poll: &PollMsg, width: f32) {
    // 顶部媒体：图片 / 视频封面 / 贴纸 / 链接。
    // `bleed` 让媒体左右铺到气泡内缘（气泡正文左右各 8pt 内缩，气泡媒体内缘 2pt），
    // 与图片 / 视频消息的出血一致；只有媒体出血，问题 / 选项 / 按钮仍保持 8pt。
    let bleed = (crate::ui::pages::message::BUBBLE_TEXT_PAD_X
        - crate::ui::pages::message::BUBBLE_MEDIA_INSET_X)
        .max(0.0);
    if let Some(media) = poll.media.as_ref() {
        poll_media_top(ui, msg_id, media, width, bleed);
        ui.add_space(8.0);
    }
    // 问题
    let poll_title = crate::i18n::tr("Poll", "PublicPoll");
    let question = if poll.question.trim().is_empty() {
        poll_title.as_str()
    } else {
        poll.question.as_str()
    };
    rich_paragraph(
        ui,
        width,
        question,
        &poll.question_entities,
        14.0,
        OPTION_LINE_H,
        theme::text_primary(),
        true,
    );

    // 描述。
    // -mt-1 把问题自身的 mb-2 吃掉 4pt，所以这里先补 4pt、再用 8pt 收尾。
    if !poll.description.trim().is_empty() {
        ui.add_space(4.0);
        rich_paragraph(
            ui,
            width,
            poll.description.as_str(),
            &poll.description_entities,
            12.0,
            16.0,
            theme::text_muted(),
            false,
        );
        ui.add_space(8.0);
    } else {
        ui.add_space(8.0);
    }

    // 重新投票是本地临时状态，不写全局状态：
    // 点「重新投票」回到选择界面，提交后由服务端 updateMessageContent 决定新结果。
    let revoting = revoting_state(ui.ctx(), msg_id);
    let show_results = show_results(poll, revoting);
    if show_results {
        results_view(ui, msg_id, poll, width);
    } else if has_voted(poll) && !poll.can_see_results && !revoting {
        hidden_results_view(ui, width);
    } else {
        selection_view(ui, msg_id, poll, width);
    }

    if show_results && is_quiz(poll) && quiz_solution_visible(poll) {
        quiz_solution(ui, msg_id, poll, width);
    }

    bottom_bar(ui, msg_id, poll, width, show_results);
}

/// 是否有选项被自己选中。
fn has_voted(poll: &PollMsg) -> bool {
    poll.options.iter().any(|option| option.chosen)
}

/// 是否展示结果界面：已关闭 → 结果；重新投票中 → 选择；
/// 其余看自己有没有投过票。
fn show_results(poll: &PollMsg, revoting: bool) -> bool {
    if poll.closed {
        return true;
    }
    if revoting {
        return false;
    }
    has_voted(poll) && poll.can_see_results
}

/// 当前是否可投票（单一判定函数，V1 要求 UI 只渲染不自行推断）。
///
/// 条件是「有 chatId + messageId、未关闭、无 vote_restriction_reason」。
/// 这里的 chat 上下文由调用方（会话页 / 线程页）保证，消息 id 是唯一能本地核实的一项：
/// `message_id <= 0`（示例数据 / 尚未落地的本地消息）一律视为没有投票上下文。
fn can_vote(poll: &PollMsg, message_id: i64) -> bool {
    crate::store::message::poll_can_vote(poll, message_id)
}

/// 「重新投票」按钮是否显示。
fn shows_revote(poll: &PollMsg, message_id: i64, show_results: bool) -> bool {
    show_results && has_voted(poll) && poll.allow_revoting && can_vote(poll, message_id)
}

/// 不可投票原因文案：5 种 pollVoteRestrictionReason 一一对应key。
///
/// key 的 restrictionText（语言包键
/// TDLib 语言包里有同名条目）；本项目 `tr` 不做占位符替换，这里的文案都不含占位符。
fn restriction_text(poll: &PollMsg) -> Option<String> {
    let text = match poll.vote_restriction.trim() {
        "pollVoteRestrictionReasonClosed" => crate::i18n::tr_owned("FinalResults"),
        "pollVoteRestrictionReasonCountryRestricted" => {
            crate::i18n::tr_owned("PollV2LimitByCountryInfo")
        }
        "pollVoteRestrictionReasonMembershipRequired" => {
            crate::i18n::tr_owned("PollV2RestrictToSubscribersInfo")
        }
        "pollVoteRestrictionReasonScheduled" => crate::i18n::tr_owned("PollResultsWillLater"),
        "pollVoteRestrictionReasonYetUnsent" => crate::i18n::tr_owned("PollResultsWillLater"),
        // `pollVoteRestrictionReasonOther` / 未知构造器：返回空串，界面会留一个
        // 空白按钮位；V3 要求点击有可见结果，这里给一句兜底说明而不是什么都不画。
        "" => return None,
        // 自有 key（没有「其他原因」这一条，不编造语言包 key）。
        _ => crate::i18n::tr("poll.voteRestrictedOther", "当前不能在此投票"),
    };
    Some(text)
}

/// 底部左侧票数文案。
///
/// `tr` 只查 key、不做占位符替换，所以模板取回来后自己替换 `{count}` / `{0}`
fn total_votes_text(poll: &PollMsg) -> String {
    if poll.total_voters <= 0 {
        return crate::i18n::tr_owned("NoVotes");
    }
    let template = crate::i18n::tr_owned("Vote");
    let count = poll.total_voters.to_string();
    template.replace("{count}", &count).replace("{0}", &count)
}

/// 投票的附加信息（匿名 / 测验 / 已结束）。
///
/// 底部只显示票数，这些标志不占版面；但信息不该丢，挂到票数行的 hover 提示上
/// 也让「匿名投票 / 测验 / 已结束」在无障碍与悬停时仍可读。
fn meta_text(poll: &PollMsg) -> String {
    let mut meta = Vec::new();
    meta.push(if poll.anonymous {
        "AnonymousPoll".to_owned()
    } else {
        "PublicPoll".to_owned()
    });
    if is_quiz(poll) {
        meta.push("QuizPoll".to_owned());
    }
    if poll.closed {
        meta.push("FinalResults".to_owned());
    }
    meta.join(" · ")
}

// ── 选择界面 ────────────────────────────────────────────────────────

/// 选择界面（分支）。
fn selection_view(ui: &mut Ui, msg_id: i64, poll: &PollMsg, width: f32) {
    let multiple = poll.allow_multiple_answers;
    let votable = can_vote(poll, msg_id);
    let mut selected = selection_state(ui.ctx(), msg_id);

    if poll.options.is_empty() {
        paragraph(
            ui,
            0.0,
            width,
            &crate::i18n::tr_owned("own.ui.no_options_yet"),
            12.0,
            theme::text_muted(),
            false,
        );
    }

    for (position, option) in poll.options.iter().enumerate() {
        if position > 0 {
            ui.add_space(OPTION_GAP_SELECT);
        }
        let option_index = option.index;
        let is_selected = selected.contains(&option_index);
        if selection_row(ui, msg_id, poll, option, is_selected, votable, width) && votable {
            // 已选再点取消；多选切成员；单选直接替换。
            if is_selected {
                selected.retain(|id| *id != option_index);
            } else {
                if !multiple {
                    selected.clear();
                }
                selected.push(option_index);
            }
            selected.sort_unstable();
            set_selection_state(ui.ctx(), msg_id, selected.clone());
        }
    }

    if votable {
        ui.add_space(BUTTON_MT);
        if vote_button(ui, poll, width, &selected) {
            // 提交后清空本地临时勾选、退出「重新投票」：结果以服务端 updateMessageContent 为准
            // （在 watch(props.content) 里做同样的事）。
            let option_ids = selected.clone();
            set_selection_state(ui.ctx(), msg_id, Vec::new());
            set_revoting_state(ui.ctx(), msg_id, false);
            super::emit_message_event(
                ui.ctx(),
                super::MessageUiEvent::PollVote {
                    message_id: msg_id,
                    option_ids,
                },
            );
        }
    } else if let Some(text) = restriction_text(poll) {
        // 不可投票时按钮位置换成原因说明。
        ui.add_space(RESTRICTION_MT);
        paragraph(ui, 0.0, width, &text, 12.0, theme::text_faint(), false);
    }
}

/// 画一行可勾选的选项，返回是否被点击。
fn selection_row(
    ui: &mut Ui,
    msg_id: i64,
    poll: &PollMsg,
    option: &PollOption,
    selected: bool,
    votable: bool,
    width: f32,
) -> bool {
    let text = option_text(option);
    let thumb_w = if option.media.is_some() {
        POLL_THUMB + CHECKBOX_GAP
    } else {
        0.0
    };
    let text_w = (width - ROW_PAD_X * 2.0 - CHECKBOX - CHECKBOX_GAP - thumb_w).max(40.0);
    let text_options = rich_options(
        OPTION_TEXT_SIZE,
        OPTION_LINE_H,
        theme::text_primary(),
        text_w,
        true,
    );
    let text_h = rich_text::height(ui, &text, &option.text_entities, &text_options);
    let content_h = text_h.max(CHECKBOX).max(if option.media.is_some() {
        POLL_THUMB
    } else {
        0.0
    });
    let height = content_h + ROW_PAD_Y * 2.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    // 选项菜单：桌面右键 / 触控长按。先记下消费标记，后面的整行消息菜单不会再抢一次。
    if let Some(pos) = crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &response) {
        emit_option_menu(ui, msg_id, option, pos);
        return false;
    }
    let painter = ui.painter();
    // V6：hover 底色与行同圆角（rounded-md = 6），并且只画在行矩形里。
    if votable && response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(6), row_hover());
    }
    // 勾选框、文字和媒体块共用整行垂直中心；有 48pt 媒体时不会再把勾选框顶到上缘。
    let checkbox = Rect::from_center_size(
        Pos2::new(rect.left() + ROW_PAD_X + CHECKBOX * 0.5, rect.center().y),
        Vec2::splat(CHECKBOX),
    );
    let radius = if poll.allow_multiple_answers {
        CornerRadius::same(5)
    } else {
        CornerRadius::same((CHECKBOX * 0.5) as u8)
    };
    if selected {
        painter.rect_filled(checkbox, radius, theme::link());
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(checkbox.center(), Vec2::splat(CHECK_ICON)),
            Color32::WHITE,
        );
    } else {
        painter.rect_stroke(
            checkbox,
            radius,
            Stroke::new(2.0, checkbox_border()),
            StrokeKind::Inside,
        );
    }
    let text_result = rich_text::paint(
        ui,
        Pos2::new(
            rect.left() + ROW_PAD_X + CHECKBOX + CHECKBOX_GAP,
            rect.center().y - text_h * 0.5,
        ),
        &text,
        &option.text_entities,
        &text_options,
    );
    if let Some(url) = text_result.clicked {
        super::emit_message_event(ui.ctx(), super::MessageUiEvent::OpenLink(url));
        return false;
    }
    // 右侧缩略图（48×48，与勾选框和文字共用整行垂直中心）。
    if let Some(media) = option.media.as_ref() {
        let thumb_rect = Rect::from_center_size(
            Pos2::new(rect.right() - ROW_PAD_X - POLL_THUMB * 0.5, rect.center().y),
            Vec2::splat(POLL_THUMB),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("poll-option-thumb", msg_id, option.index))
                .max_rect(thumb_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        // 缩略图自己也挂点击：点图开查看器，点行其余部分仍然是勾选 / 提交。
        let thumb_resp = child
            .interact(
                thumb_rect,
                child.scope_id().with("poll-thumb"),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        poll_media_thumb(&mut child, media);
        if let Some(pos) =
            crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &thumb_resp)
        {
            emit_option_menu(ui, msg_id, option, pos);
            return false;
        }
        if thumb_resp.clicked() {
            emit_poll_media_click(ui, msg_id, media);
            // 吃掉这次点击：缩略图在行矩形内部，否则同一帧还会被当成「勾选这一项」。
            return false;
        }
    }
    if votable && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

/// 底部整宽「投票」按钮；返回是否被点击（不该提交时点击无效，与 disabled 一致）。
fn vote_button(ui: &mut Ui, poll: &PollMsg, width: f32, selected: &[i32]) -> bool {
    // 按钮自身可用性只关心「勾了没 / 有没有 pending 的 setPollAnswer」；
    // 投票上下文（关闭 / 限制 / 消息 id）由外层 can_vote 判定，这里不重复。
    let enabled = can_submit(poll, selected);
    let height = OPTION_LINE_H + BUTTON_PAD_Y * 2.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let painter = ui.painter();
    if enabled {
        let fill = if response.hovered() {
            hovered_button_fill()
        } else {
            theme::link()
        };
        painter.rect_filled(rect, CornerRadius::same(BUTTON_RADIUS), fill);
    } else {
        // disabled:opacity-40 —— 整按钮（底 + 字）都降到 40%。
        painter.rect_filled(
            rect,
            CornerRadius::same(BUTTON_RADIUS),
            theme::link().gamma_multiply(0.4),
        );
    }
    let label = crate::i18n::tr_owned("PollSubmitVotesNoCaps");
    let galley = painter.layout_no_wrap(
        label,
        FontId::proportional(OPTION_TEXT_SIZE),
        if enabled {
            Color32::WHITE
        } else {
            Color32::WHITE.gamma_multiply(0.4)
        },
    );
    painter.galley(
        rect.center() - galley.size() * 0.5,
        galley,
        if enabled {
            Color32::WHITE
        } else {
            Color32::WHITE.gamma_multiply(0.4)
        },
    );
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    enabled && response.clicked()
}

/// 投票按钮是否可提交：勾了至少一项且没有 pending 的 setPollAnswer。
fn can_submit(poll: &PollMsg, selected: &[i32]) -> bool {
    !selected.is_empty() && !poll.options.iter().any(|option| option.being_chosen)
}

// ── 结果界面 ────────────────────────────────────────────────────────

/// 结果界面（分支）。
fn results_view(ui: &mut Ui, msg_id: i64, poll: &PollMsg, width: f32) {
    let marks = quiz_marks(poll, is_quiz(poll));
    for (position, option) in poll.options.iter().enumerate() {
        if position > 0 {
            ui.add_space(OPTION_GAP_RESULT);
        }
        // 进度条首帧从 0 长到 percent 宽度
        let anim = bar_anim(ui, msg_id, position);
        let mark = marks.get(position).copied().unwrap_or(Mark::None);
        result_row(ui, msg_id, option, mark, width, anim);
    }
}

/// 画一行结果：左列百分比 + 自己对勾，右列富文本 + 最近投票者 + 进度条。
fn result_row(ui: &mut Ui, msg_id: i64, option: &PollOption, mark: Mark, width: f32, anim: f32) {
    let percent = option.percent.clamp(0, 100);
    let percent_galley = ui.painter().layout_no_wrap(
        format!("{percent}%"),
        FontId::proportional(PERCENT_SIZE),
        theme::text_faint(),
    );
    // 左列宽度取「百分比文字」和「标记图标」的较大者：两行都左对齐。
    let left_w = percent_galley.size().x.max(MARK);
    let gap = CHECKBOX_GAP;
    let thumb_w = if option.media.is_some() {
        POLL_THUMB + CHECKBOX_GAP
    } else {
        0.0
    };
    let voters = result_voters(option);
    let voter_w = voter_stack_width(&voters);
    let voter_gap = if voter_w > 0.0 { CHECKBOX_GAP } else { 0.0 };
    let right_w = (width - left_w - gap - thumb_w - voter_gap - voter_w).max(40.0);
    let text = option_text(option);
    let text_options = rich_options(
        OPTION_TEXT_SIZE,
        OPTION_LINE_H,
        theme::text_primary(),
        right_w,
        true,
    );
    let text_h = rich_text::height(ui, &text, &option.text_entities, &text_options);
    // 左列高度：百分比行 + 标记（CheckCircle 用 -mt-0.5 贴上去）。
    let badge = result_badge(option, mark);
    let left_h = percent_galley.size().y
        + if badge.is_some() {
            (MARK - 2.0).max(0.0)
        } else {
            0.0
        };
    let right_h = text_h + BAR_GAP + BAR_H;
    let height = left_h.max(right_h).max(if option.media.is_some() {
        POLL_THUMB
    } else {
        0.0
    });
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if let Some(pos) = crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &response) {
        emit_option_menu(ui, msg_id, option, pos);
    }
    // 右侧缩略图在投票者头像左边；缩略图自身仍只处理左键打开媒体。
    // 必须在拿 `painter` 之前画：它会再借一次 `ui`（`new_child`），
    // 与 `ui.painter()` 的不可变借用冲突。
    if let Some(media) = option.media.as_ref() {
        let thumb_rect = Rect::from_min_size(
            Pos2::new(rect.right() - voter_w - voter_gap - POLL_THUMB, rect.top()),
            Vec2::splat(POLL_THUMB),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("poll-result-thumb", msg_id, option.index))
                .max_rect(thumb_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        let thumb_resp = child
            .interact(
                thumb_rect,
                child.scope_id().with("poll-result-thumb"),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        poll_media_thumb(&mut child, media);
        if let Some(pos) =
            crate::ui::components::touch::secondary_or_long_press(ui.ctx(), &thumb_resp)
        {
            emit_option_menu(ui, msg_id, option, pos);
        } else if thumb_resp.clicked() {
            emit_poll_media_click(ui, msg_id, media);
        }
    }
    paint_voter_stack(ui, rect, &voters);
    let painter = ui.painter();

    painter.galley(rect.left_top(), percent_galley.clone(), theme::text_faint());
    if let Some(badge) = badge {
        let icon_rect = Rect::from_min_size(
            Pos2::new(rect.left(), rect.top() + percent_galley.size().y - 2.0),
            Vec2::splat(MARK),
        );
        paint_badge(ui, badge, icon_rect);
    }
    let text_x = rect.left() + left_w + gap;
    let text_result = rich_text::paint(
        ui,
        Pos2::new(text_x, rect.top()),
        &text,
        &option.text_entities,
        &text_options,
    );
    if let Some(url) = text_result.clicked {
        super::emit_message_event(ui.ctx(), super::MessageUiEvent::OpenLink(url));
    }
    // 进度条：与选项文字左对齐，轨道 gray-200，填充链接蓝，宽度 = percent% * 动画进度。
    let bar = Rect::from_min_size(
        Pos2::new(text_x, rect.top() + text_h + BAR_GAP),
        Vec2::new(right_w, BAR_H),
    );
    let radius = CornerRadius::same((BAR_H * 0.5) as u8);
    painter.rect_filled(bar, radius, track_color());
    if percent > 0 && anim > 0.0 {
        let fill_w = (bar.width() * percent as f32 / 100.0 * anim)
            .max(2.0)
            .min(bar.width());
        painter.rect_filled(
            Rect::from_min_size(bar.min, Vec2::new(fill_w, bar.height())),
            radius,
            theme::link(),
        );
    }
}

/// 结果界面左列要画的标记：测验对/错优先，其次是自己选中项的 CheckCircle。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ResultBadge {
    /// 测验答对（CheckCheck，绿色）。
    Correct,
    /// 测验答错（项目图标表没有叉号语义图标，用 Close 顶替）。
    Wrong,
    /// 自己投了这个选项（CheckCircleIcon：圆 + 勾，链接蓝）。
    Chosen,
}

fn result_badge(option: &PollOption, mark: Mark) -> Option<ResultBadge> {
    match mark {
        Mark::Correct => Some(ResultBadge::Correct),
        Mark::Wrong => Some(ResultBadge::Wrong),
        Mark::None if option.chosen => Some(ResultBadge::Chosen),
        Mark::None => None,
    }
}

/// 画结果界面左列的标记。
///
/// 「自己选的」在 是 lucide 的 `CheckCircleIcon`（实心圆 + 白勾）。项目图标表里
/// 没有 CheckCircle，而 H2 不许手改生成数据，这里按同一语义画：链接蓝实心圆 + 白 Check，
/// 观感保持一致，也不引入新图标。
fn paint_badge(ui: &Ui, badge: ResultBadge, rect: Rect) {
    match badge {
        ResultBadge::Correct => icons::paint(ui, Icon::CheckCheck, rect, theme::ONLINE_GREEN),
        ResultBadge::Wrong => icons::paint(ui, Icon::Close, rect, theme::error()),
        ResultBadge::Chosen => {
            ui.painter()
                .circle_filled(rect.center(), rect.width() * 0.5, theme::link());
            icons::paint(
                ui,
                Icon::Check,
                Rect::from_center_size(rect.center(), Vec2::splat(rect.width() * 0.62)),
                Color32::WHITE,
            );
        }
    }
}

// ── 公共小工具 ──────────────────────────────────────────────────────

/// 测验选项的对/错标记。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mark {
    None,
    Correct,
    Wrong,
}

fn hidden_results_view(ui: &mut Ui, width: f32) {
    paragraph(
        ui,
        0.0,
        width,
        &crate::i18n::tr_owned("PollResultsWillLater"),
        12.0,
        theme::text_muted(),
        false,
    );
}

fn quiz_solution_visible(poll: &PollMsg) -> bool {
    if poll.explanation.trim().is_empty() && poll.explanation_media.is_none() {
        return false;
    }
    poll.closed
        || poll
            .options
            .iter()
            .any(|option| option.chosen && !option.correct)
}

fn quiz_solution(ui: &mut Ui, msg_id: i64, poll: &PollMsg, width: f32) {
    ui.add_space(12.0);
    let (rule, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    ui.painter().line_segment(
        [rule.left_center(), rule.right_center()],
        Stroke::new(1.0, theme::divider()),
    );
    ui.add_space(8.0);
    if !poll.explanation.trim().is_empty() {
        rich_paragraph(
            ui,
            width,
            poll.explanation.as_str(),
            &poll.explanation_entities,
            13.0,
            18.0,
            theme::text_primary(),
            false,
        );
    }
    if let Some(media) = poll.explanation_media.as_ref() {
        ui.add_space(8.0);
        poll_media_top(ui, msg_id, media, width, 0.0);
    }
}

fn result_voters(option: &PollOption) -> Vec<&PollVoter> {
    option
        .recent_voters
        .iter()
        .filter(|voter| !voter.title.trim().is_empty())
        .take(5)
        .collect()
}

fn voter_stack_width(voters: &[&PollVoter]) -> f32 {
    if voters.is_empty() {
        0.0
    } else {
        VOTER_AVATAR + (voters.len() - 1) as f32 * 10.0
    }
}

fn paint_voter_stack(ui: &Ui, row: Rect, voters: &[&PollVoter]) {
    let total = voter_stack_width(voters);
    if total <= 0.0 {
        return;
    }
    let start = Pos2::new(row.right() - total, row.top() + 2.0);
    for (index, voter) in voters.iter().enumerate() {
        let rect = Rect::from_min_size(
            start + Vec2::new(index as f32 * 10.0, 0.0),
            Vec2::splat(VOTER_AVATAR),
        );
        ui.painter()
            .circle_filled(rect.center(), rect.width() * 0.5 + 2.0, theme::card_bg());
        avatars::paint_account(
            ui,
            rect,
            &voter.title,
            voter.accent,
            voter.photo.as_ref(),
            voter.deleted,
            100,
            false,
            crate::tdlib::queue::Priority::Normal,
        );
    }
}

fn rich_options(
    size: f32,
    line_height: f32,
    color: Color32,
    max_width: f32,
    interactive: bool,
) -> rich_text::Options {
    rich_text::Options {
        size,
        line_height,
        color,
        brand: theme::brand(),
        max_width,
        interactive,
        bold: false,
    }
}

fn rich_paragraph(
    ui: &mut Ui,
    width: f32,
    text: &str,
    entities: &[TextEntity],
    size: f32,
    line_height: f32,
    color: Color32,
    bold: bool,
) -> f32 {
    let text = text.trim_end();
    if text.is_empty() {
        return 0.0;
    }
    let mut options = rich_options(size, line_height, color, width, true);
    options.bold = bold;
    let height = rich_text::height(ui, text, entities, &options);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painted = rich_text::paint(ui, rect.min, text, entities, &options);
    if let Some(url) = painted.clicked {
        super::emit_message_event(ui.ctx(), super::MessageUiEvent::OpenLink(url));
    }
    height
}

fn option_menu_id() -> egui::Id {
    egui::Id::unique("tdeeeg-poll-option-menu-click")
}

fn emit_option_menu(ui: &Ui, message_id: i64, option: &PollOption, position: Pos2) {
    let frame = ui.ctx().cumulative_frame_nr();
    ui.ctx()
        .data_mut(|data| data.insert_temp(option_menu_id(), frame));
    super::emit_message_event(
        ui.ctx(),
        super::MessageUiEvent::PollOptionMenu {
            message_id,
            option_id: option.id.clone(),
            option_index: option.index,
            position,
        },
    );
}

/// 本帧的右键 / 长按已经由单选项菜单消费，整条消息菜单必须避让。
pub(super) fn consumed_option_menu(ctx: &egui::Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|data| data.get_temp::<u64>(option_menu_id()) == Some(frame))
}

/// 顶部媒体：图片 / 视频封面 / 贴纸 / 链接预览 / 位置。
///
/// 布局 + `rounded-lg`：
/// - 图片类按**原始宽高比**收进卡片宽度，最高不超过 `POLL_MEDIA_MAX_H`；
/// - 视频封面右上角叠一个播放角标；
/// - 链接画成「站点名 + 标题」两行小卡片，位置画成「定位图标 + 文案」一行；
/// - 贴纸复用消息贴纸的实时 TGS / WebP / WebM 渲染，文件退化成一行图标；
/// - 音频复用普通音乐消息卡；链接与位置整块可点并走各自的跳转入口。
fn poll_media_top(ui: &mut Ui, msg_id: i64, media: &PollMediaItem, width: f32, bleed: f32) {
    match media.kind {
        PollMediaKind::Photo | PollMediaKind::Video | PollMediaKind::Animation => {
            // 出血：媒体区左右各外扩 `bleed`（气泡正文内边距 8 - 气泡媒体内缘 2），
            // 贴合气泡边缘，和图片 / 视频消息的出血方式一致（见 mod.rs 的
            // media_bubble_block）。文字部分仍然保持 8pt 内缩，不受影响。
            //
            // 关键：**布局只占 `width`**，多出来的 2×bleed 靠绘制矩形外扩实现。
            // 如果直接把 allocate 的尺寸放大成 media_width，气泡会被撑宽 12pt，
            // 媒体又退回「左右各留 8pt」的老样子（消肿了内边距却胖了气泡）。
            let media_width = width + bleed * 2.0;
            let size = poll_media_size(media, media_width);
            let (slot, _) = ui.allocate_exact_size(Vec2::new(width, size.y), Sense::hover());
            let rect = Rect::from_min_size(slot.left_top() - Vec2::new(bleed, 0.0), size);
            // 命中区用出血后的真实矩形：左右两条 6pt 也要能点开。
            let response = ui.interact(
                rect,
                ui.scope_id().with(("poll-media", msg_id)),
                Sense::click(),
            );
            let photo = media.photo.as_ref();
            let _ = crate::ui::pages::message::media_cache::paint_fit(
                ui,
                rect,
                photo.map(|photo| photo.file_id).unwrap_or(0),
                photo.and_then(|photo| photo.local_path.as_deref()),
                photo,
                // 气泡 12 减去内缘 2 的同心圆角：10pt，四角一致。
                CornerRadius::same(poll_media_radius_pct(rect)),
                // 顶部媒体不放大到原图：卡片里只要一张够清楚的预览。
                false,
                crate::tdlib::queue::Priority::High,
                // 盒子已按真实宽高比算准（见 poll_media_size），cover 不再裁掉内容。
                crate::ui::pages::message::media_cache::Fit::Cover,
            );
            // 视频封面叠播放角标。
            if matches!(media.kind, PollMediaKind::Video | PollMediaKind::Animation) {
                paint_play_badge(ui, rect);
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked() {
                emit_poll_media_click(ui, msg_id, media);
            }
        }
        PollMediaKind::Sticker => {
            let max_side = 96.0_f32.min(width + bleed * 2.0).max(48.0);
            let (sw, sh) = if media.width > 0 && media.height > 0 {
                (media.width as f32, media.height as f32)
            } else {
                (1.0, 1.0)
            };
            let scale = (max_side / sw).min(max_side / sh);
            let size = Vec2::new((sw * scale).max(1.0), (sh * scale).max(1.0));
            let (slot, _) = ui.allocate_exact_size(Vec2::new(width, size.y), Sense::hover());
            let rect = Rect::from_min_size(slot.left_top() - Vec2::new(bleed, 0.0), size);
            let response = ui.interact(
                rect,
                ui.scope_id().with(("poll-media", msg_id)),
                Sense::click(),
            );
            let item = poll_sticker_item(media);
            let _ = super::sticker::paint_sticker_art(
                ui,
                rect,
                &item,
                crate::tdlib::queue::Priority::High,
                true,
            );
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked() {
                emit_poll_media_click(ui, msg_id, media);
            }
        }
        PollMediaKind::Link => {
            let top_left = ui.cursor().min;
            let title = if media.title.trim().is_empty() {
                media.url.as_str()
            } else {
                media.title.as_str()
            };
            let mut height = 0.0;
            if !media.site.trim().is_empty() {
                height += paragraph(ui, 0.0, width, &media.site, 11.0, theme::link(), false);
            }
            if !title.trim().is_empty() {
                height += paragraph(ui, 0.0, width, title, 13.0, theme::text_primary(), true);
            }
            if !media.description.trim().is_empty() {
                height += paragraph(
                    ui,
                    0.0,
                    width,
                    &media.description,
                    12.0,
                    theme::text_muted(),
                    false,
                );
            }
            let bottom = ui.cursor().min.y;
            if !media.url.trim().is_empty() && height > 0.0 {
                let rect = Rect::from_min_max(
                    top_left,
                    Pos2::new(top_left.x + width, bottom.max(top_left.y + 16.0)),
                );
                let response = ui.interact(
                    rect,
                    ui.scope_id().with(("poll-link", msg_id)),
                    Sense::click(),
                );
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if response.clicked() {
                    emit_poll_media_click(ui, msg_id, media);
                }
            }
        }
        PollMediaKind::Location => {
            let top_left = ui.cursor().min;
            let text = if media.location_text.trim().is_empty() {
                crate::i18n::tr_owned("AttachLocation")
            } else {
                media.location_text.clone()
            };
            let text_h = paragraph(ui, 18.0, width, &text, 13.0, theme::text_primary(), false);
            let row_h = text_h.max(18.0);
            let rect = Rect::from_min_size(top_left, Vec2::new(width, row_h));
            let icon = Rect::from_center_size(
                Pos2::new(rect.left() + 7.0, rect.center().y),
                Vec2::splat(14.0),
            );
            icons::paint(ui, Icon::MapPin, icon, theme::error());
            let response = ui.interact(
                rect,
                ui.scope_id().with(("poll-location", msg_id)),
                Sense::click(),
            );
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked() {
                emit_poll_media_click(ui, msg_id, media);
            }
        }
        PollMediaKind::Audio => poll_music_top(ui, msg_id, media, width),
        PollMediaKind::Document => {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let icon = Rect::from_min_size(ui.cursor().min, Vec2::splat(14.0));
                icons::paint(ui, Icon::FileText, icon, theme::link());
                ui.add_space(14.0);
                let name = if media.file_name.trim().is_empty() {
                    crate::i18n::tr("AttachFile", "FilesDataUsage")
                } else {
                    media.file_name.clone()
                };
                paragraph(
                    ui,
                    0.0,
                    (width - 18.0).max(40.0),
                    &name,
                    13.0,
                    theme::text_primary(),
                    false,
                );
            });
        }
    }
}

/// 投票顶部音乐：直接复用普通音乐消息的音频卡与 `AudioUiEvent`。
///
/// 投票没有独立的音频消息 content，这里用同一对 `message id + file id` 构造一个只填
/// `id` 的临时 `MessageView`。音频卡只读取 `msg.id`，播放状态与点击事件因此沿用
/// `toggle_audio_message → music_player` 的完整链路，不再维护第二套播放器。
fn poll_music_top(ui: &mut Ui, msg_id: i64, media: &PollMediaItem, width: f32) {
    let title = if media.file_name.trim().is_empty() {
        crate::i18n::tr_owned("AttachMusic")
    } else {
        media.file_name.clone()
    };
    let item = FileItem {
        name: title.clone(),
        size: media.file_size.max(0),
        audio: true,
        duration: media.duration,
        performer: media.performer.clone(),
        title,
        thumb: media.photo.clone(),
        local_path: media.local_path.clone().or_else(|| {
            (media.file_id > 0)
                .then(|| crate::store::media_files::get(media.file_id))
                .flatten()
        }),
        file_id: media.file_id.max(0),
        ..Default::default()
    };
    let mut message = MessageView::default();
    message.id = msg_id;
    let _ = super::file::audio(ui, &message, &item, Some(width));
}

/// 点击投票媒体：交给 App 打开查看器 / 播放器。
///
/// 视频与动图要打开的是**视频文件**（`file_id`），不是封面缩略图；其余用缩略图句柄。
fn emit_poll_media_click(ui: &mut Ui, msg_id: i64, media: &PollMediaItem) {
    match media.kind {
        PollMediaKind::Link => {
            let url = media.url.trim();
            if url.is_empty() {
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.appdata.this_media_can_t_be_opened_right_now",
                ));
                return;
            }
            super::emit_message_event(ui.ctx(), super::MessageUiEvent::OpenLink(url.to_string()));
            return;
        }
        PollMediaKind::Location => {
            if !media.latitude.is_finite()
                || !media.longitude.is_finite()
                || (media.latitude == 0.0 && media.longitude == 0.0)
            {
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.appdata.this_media_can_t_be_opened_right_now",
                ));
                return;
            }
            super::map_view::open_in_maps(ui.ctx(), media.latitude, media.longitude);
            return;
        }
        _ => {}
    }
    let playable = matches!(media.kind, PollMediaKind::Video | PollMediaKind::Animation);
    let file_id = if playable && media.file_id > 0 {
        media.file_id
    } else {
        media.photo.as_ref().map(|photo| photo.file_id).unwrap_or(0)
    };
    if file_id <= 0 {
        crate::ui::components::toast::info(crate::i18n::tr_owned(
            "own.appdata.this_media_can_t_be_opened_right_now",
        ));
        return;
    }
    super::emit_message_event(
        ui.ctx(),
        super::MessageUiEvent::PollMedia {
            message_id: msg_id,
            file_id,
            playable,
        },
    );
}

/// 顶部媒体的显示尺寸：**严格保持原图宽高比**，收进 `width × POLL_MEDIA_MAX_H`。
///
/// 为什么必须保持宽高比：`media_cache::paint` 内部是 `Fit::Cover`（等比铺满 +
/// 居中裁切）。只要盒子比例 ≠ 原图比例，cover 就会切掉画面；例如 1148×1080 的视频
/// 会被纵向裁掉约四成，因此必须保持媒体宽高比。
///
/// 做法：
/// 1. 先按 `min(max_w/sw, max_h/sh)` 一次性等比缩放，盒子比例天然 == 原图比例，
///    cover 不裁任何像素；
/// 2. 「放大到铺满卡片宽度」只在**放大后高度不超上限**时做：横图 / 方图会铺满，
///    超高竖图改成「高度触顶、宽度等比收窄」，宁可变窄也不切画面。
fn poll_media_size(media: &PollMediaItem, width: f32) -> Vec2 {
    let max_w = width.max(40.0);
    let max_h = POLL_MEDIA_MAX_H;
    // 宽高未知（旧数据 / 解析失败）时按 4:3 兜底，这是唯一会偏离原图比例的情况。
    let (sw, sh) = if media.width > 0 && media.height > 0 {
        (media.width as f32, media.height as f32)
    } else {
        (4.0, 3.0)
    };
    // 等比缩放系数：先算「收进盒子」的系数，再尝试「放大到铺满宽度」。
    //
    // 关键：投票媒体按卡片宽度铺满（横图就是满宽），
    // 所以放大是默认行为，只有「放大后高度会超上限」时才退回按高度封顶。
    // 注意这里**不做 `.min(1.0)`**：那会让下面「放大到满宽」的分支永远进不去，
    // 结果就是小图按原始像素显示、大图才满宽，同一列表里大小飘忽。
    let mut scale = (max_w / sw).min(max_h / sh);
    if sw * scale < max_w {
        // 想铺满宽度：高度还够就放大；不够就维持按高度封顶的系数。
        let grow = max_w / (sw * scale);
        if sh * scale * grow <= max_h {
            scale *= grow;
        }
    }
    let (w, h) = (sw * scale, sh * scale);
    // 尺寸取整到 1/4 pt：0.25pt 内的差不会让 cover 切出可见像素，但能避免
    // 浮点误差把盒子算成 320.0001 × 301.0001 这种裁掉半列的诡异值。
    Vec2::new(
        (w.max(1.0) * 4.0).round() / 4.0,
        (h.max(1.0) * 4.0).round() / 4.0,
    )
}

/// 顶部媒体贴气泡内缘时的圆角（百分比，`media_cache` 的烘焙口径）。
///
/// 与 `media.rs::single_media_radii` 一致：媒体相对气泡四周各内缩 2pt，
/// 要和外气泡（12pt）同心，内半径就是 10pt。`media_cache` 的圆角是
/// 「相对纹理短边的百分比 × 100」，所以按矩形短边反算，屏幕上落回 10pt。
fn poll_media_radius_pct(rect: Rect) -> u8 {
    let radius = crate::ui::pages::message::BUBBLE_RADIUS
        .saturating_sub(crate::ui::pages::message::BUBBLE_MEDIA_INSET_X as u8)
        as f32;
    let short = rect.width().min(rect.height()).max(1.0);
    ((radius * 200.0 / short).round() as u8).clamp(1, 100)
}

/// 视频 / 动图封面上的播放角标：半透明圆底 + 白色三角。
fn paint_play_badge(ui: &Ui, rect: Rect) {
    const SIDE: f32 = 40.0;
    let center = rect.center();
    ui.painter().circle_filled(
        center,
        SIDE * 0.5,
        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 90),
    );
    let r = SIDE * 0.18;
    let points = vec![
        Pos2::new(center.x - r * 0.7, center.y - r),
        Pos2::new(center.x - r * 0.7, center.y + r),
        Pos2::new(center.x + r, center.y),
    ];
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        egui::Color32::WHITE,
        egui::Stroke::NONE,
    ));
}

/// 选项右侧的小图 / 贴纸 / 链接方块。
fn poll_media_thumb(ui: &mut Ui, media: &PollMediaItem) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(POLL_THUMB), Sense::hover());
    match media.kind {
        PollMediaKind::Photo | PollMediaKind::Video | PollMediaKind::Animation => {
            let photo = media.photo.as_ref();
            let _ = crate::ui::pages::message::media_cache::paint(
                ui,
                rect,
                photo.map(|photo| photo.file_id).unwrap_or(0),
                photo.and_then(|photo| photo.local_path.as_deref()),
                photo,
                CornerRadius::same(POLL_THUMB_RADIUS),
                false,
                crate::tdlib::queue::Priority::High,
            );
            if matches!(media.kind, PollMediaKind::Video) {
                paint_play_badge(ui, rect);
            }
        }
        PollMediaKind::Sticker => {
            let item = poll_sticker_item(media);
            let _ = super::sticker::paint_sticker_art(
                ui,
                rect,
                &item,
                crate::tdlib::queue::Priority::High,
                true,
            );
        }
        PollMediaKind::Link => {
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(POLL_THUMB_RADIUS),
                theme::blend(theme::card_bg(), theme::link(), 0.12),
            );
            let icon = Rect::from_center_size(rect.center(), Vec2::splat(20.0));
            icons::paint(ui, Icon::ExternalLink, icon, theme::link());
        }
        PollMediaKind::Location => {
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(POLL_THUMB_RADIUS),
                theme::blend(theme::card_bg(), theme::link(), 0.12),
            );
            let icon = Rect::from_center_size(rect.center(), Vec2::splat(20.0));
            icons::paint(ui, Icon::MapPin, icon, theme::link());
        }
        PollMediaKind::Audio | PollMediaKind::Document => {
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(POLL_THUMB_RADIUS),
                theme::blend(theme::card_bg(), theme::link(), 0.12),
            );
            let icon = Rect::from_center_size(rect.center(), Vec2::splat(20.0));
            icons::paint(
                ui,
                if matches!(media.kind, PollMediaKind::Audio) {
                    Icon::Music
                } else {
                    Icon::FileText
                },
                icon,
                theme::link(),
            );
        }
    }
}

fn poll_sticker_item(media: &PollMediaItem) -> StickerItem {
    StickerItem {
        width: media.width,
        height: media.height,
        animated: media.animated,
        format: media.sticker_format,
        file_id: media.file_id,
        local_path: media.local_path.clone(),
        thumbnail: media.photo.clone(),
        ..Default::default()
    }
}

/// 选项显示文案（空白选项给占位，避免画出空行看不见）。
fn option_text(option: &PollOption) -> String {
    if !option.text.trim().is_empty() {
        return option.text.clone();
    }
    let text = option.text.trim();
    if text.is_empty() {
        crate::i18n::tr("OptionHint", "PollMenuTabOption").to_owned()
    } else {
        text.to_owned()
    }
}

/// 行 hover 底色：`hover:bg-black/5`（深色 `hover:bg-white/10`）。
fn row_hover() -> Color32 {
    if theme::is_dark() {
        Color32::from_white_alpha(26)
    } else {
        Color32::from_black_alpha(13)
    }
}

/// 勾选框未选中时的边框。
fn checkbox_border() -> Color32 {
    theme::blend(theme::card_bg(), theme::text_primary(), 0.22)
}

/// 投票按钮 hover 底色：`hover:bg-blue-600`（比链接蓝深一档）。
fn hovered_button_fill() -> Color32 {
    theme::blend(theme::link(), Color32::BLACK, 0.12)
}

/// 进度条轨道底色：卡片底混一点主文字色（浅色主题变灰 ≈ gray-200、深色变亮 ≈ gray-700）。
fn track_color() -> Color32 {
    theme::blend(theme::card_bg(), theme::text_primary(), 0.06)
}

/// 进度条宽度动画进度（0..1）：首次绘制时记下起始时间，250ms 内 ease-out 收满。
/// 纯视觉状态存在 ctx.data 里（每条消息每个选项一个 key），不涉及任何 IO。
fn bar_anim(ui: &Ui, msg_id: i64, index: usize) -> f32 {
    let key = egui::Id::unique(("msg-poll-bar-anim", msg_id, index));
    let now = ui.ctx().input(|input| input.time);
    let start = match ui.ctx().data_mut(|data| data.get_temp::<f64>(key)) {
        Some(start) => start,
        None => {
            ui.ctx().data_mut(|data| data.insert_temp(key, now));
            now
        }
    };
    let delay = index as f64 * BAR_STAGGER_SECS;
    let t = ((now - start - delay) / BAR_ANIM_SECS).clamp(0.0, 1.0) as f32;
    if t < 1.0 {
        // 动画还没跑完，主动请求下一帧。
        ui.ctx().request_repaint();
    }
    // ease-out cubic：起手快、收尾稳
    1.0 - (1.0 - t).powi(3)
}

/// 是否为测验投票。
fn is_quiz(poll: &PollMsg) -> bool {
    poll.kind.eq_ignore_ascii_case("pollTypeQuiz")
}

/// 测验的对/错标记：保持一致，只在结果已定（已结束）或自己投过票时揭示。
fn quiz_marks(poll: &PollMsg, quiz: bool) -> Vec<Mark> {
    let mut marks = vec![Mark::None; poll.options.len()];
    if !quiz {
        return marks;
    }
    if !(poll.closed || poll.options.iter().any(|option| option.chosen)) {
        return marks;
    }
    let correct = correct_indices(poll);
    if correct.is_empty() {
        return marks;
    }
    for (index, option) in poll.options.iter().enumerate() {
        marks[index] = if correct.contains(&index) {
            Mark::Correct
        } else if option.chosen {
            // 自己选了但不是正确答案：打叉（选错的选项同样标出）。
            Mark::Wrong
        } else {
            Mark::None
        };
    }
    marks
}

/// 测验的「正确答案」下标集合。
///
/// 只信 TDLib 的真实数据：`PollOption.correct`（来自 `pollTypeQuiz.correct_option_ids`
/// 或新版 `pollOption.is_correct`）。答案未揭晓 / 数据缺失时返回空集合，
/// 由 [quiz_marks] 保持不标记——绝不按票数猜（票数最高的选项未必是正确答案）。
fn correct_indices(poll: &PollMsg) -> Vec<usize> {
    poll.options
        .iter()
        .enumerate()
        .filter(|(_, option)| option.correct)
        .map(|(index, _)| index)
        .collect()
}

// ── 底部栏 ──────────────────────────────────────────────────────────

/// 底部票数栏。
fn bottom_bar(ui: &mut Ui, msg_id: i64, poll: &PollMsg, width: f32, show_results: bool) {
    if has_voted(poll) && !poll.can_see_results && !poll.closed && !show_results {
        return;
    }
    ui.add_space(BOTTOM_MT);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 14.0), Sense::hover());
    let painter = ui.painter();
    let votes_galley = painter.layout_no_wrap(
        total_votes_text(poll),
        FontId::proportional(BOTTOM_SIZE),
        theme::text_faint(),
    );
    painter.galley(
        Pos2::new(rect.left(), rect.center().y - votes_galley.size().y * 0.5),
        votes_galley,
        theme::text_faint(),
    );
    // 匿名 / 测验 / 已结束不占版面（也不显示），挂到票数行的悬停提示上。
    // 悬停提示是拼接串（"公开投票 · 测验 · 已结束"），逐段走 tr_owned 才能命中分片映射。
    let meta = meta_text(poll)
        .split(" · ")
        .map(crate::i18n::tr_owned)
        .collect::<Vec<_>>()
        .join(" · ");
    let _ = response.on_hover_text(meta);

    if !shows_revote(poll, msg_id, show_results) {
        return;
    }
    let label = crate::i18n::tr("content.revote", "own.common.vote_again");
    let galley =
        ui.painter()
            .layout_no_wrap(label, FontId::proportional(BOTTOM_SIZE), theme::link());
    let btn_rect = Rect::from_min_size(
        Pos2::new(
            rect.right() - galley.size().x,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley.size(),
    );
    let btn = ui.interact(
        btn_rect,
        ui.scope_id().with(("poll-revote", msg_id)),
        Sense::click(),
    );
    ui.painter().galley(btn_rect.min, galley, theme::link());
    if btn.hovered() {
        // `hover:underline`
        ui.painter().line_segment(
            [
                Pos2::new(btn_rect.left(), btn_rect.bottom()),
                Pos2::new(btn_rect.right(), btn_rect.bottom()),
            ],
            Stroke::new(1.0, theme::link()),
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if btn.clicked() {
        start_revote(ui, msg_id, poll);
    }
}

/// 进入「重新投票」：勾选状态预填当前已选项，界面切回选择界面。
fn start_revote(ui: &Ui, msg_id: i64, poll: &PollMsg) {
    let chosen = poll
        .options
        .iter()
        .enumerate()
        .filter(|(_, option)| option.chosen)
        .map(|(index, _)| index as i32)
        .collect::<Vec<_>>();
    set_selection_state(ui.ctx(), msg_id, chosen);
    set_revoting_state(ui.ctx(), msg_id, true);
}

// ── 本地临时状态（ctx.data，按 msg_id）───────────────────────────────

fn selection_state(ctx: &egui::Context, msg_id: i64) -> Vec<i32> {
    ctx.data_mut(|data| {
        data.get_temp::<Vec<i32>>(egui::Id::unique(("msg-poll-selection", msg_id)))
            .unwrap_or_default()
    })
}

fn set_selection_state(ctx: &egui::Context, msg_id: i64, ids: Vec<i32>) {
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::unique(("msg-poll-selection", msg_id)), ids);
    });
}

fn revoting_state(ctx: &egui::Context, msg_id: i64) -> bool {
    ctx.data_mut(|data| {
        data.get_temp::<bool>(egui::Id::unique(("msg-poll-revoting", msg_id)))
            .unwrap_or(false)
    })
}

fn set_revoting_state(ctx: &egui::Context, msg_id: i64, value: bool) {
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::unique(("msg-poll-revoting", msg_id)), value);
    });
}

// ── 文本绘制 ────────────────────────────────────────────────────────

/// 画一段自动换行文字（返回占用高度）；bold 用 0.4pt 偏移重绘模拟微粗
/// （egui 的 RichText::strong() 只改颜色，没有粗体字形）。
fn paragraph(
    ui: &mut Ui,
    x_off: f32,
    width: f32,
    text: &str,
    size: f32,
    color: Color32,
    bold: bool,
) -> f32 {
    let text = text.trim_end();
    if text.is_empty() {
        return 0.0;
    }
    let wrap = (width - x_off).max(32.0);
    let galley = ui
        .painter()
        .layout(text.to_owned(), FontId::proportional(size), color, wrap);
    let height = galley.size().y;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let pos = rect.min + Vec2::new(x_off, 0.0);
    if bold {
        ui.painter()
            .galley(pos + Vec2::new(0.4, 0.0), galley.clone(), color);
    }
    ui.painter().galley(pos, galley, color);
    height
}
