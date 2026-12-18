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
    MessageContent, MessageView, PollMediaItem, PollMediaKind, PollMsg, PollOption,
};
use crate::theme;
use crate::ui::components::icons::{self, Icon};

/// 卡片固定宽度（内容驱动）：min-w-50 = 200px，桌面消息区取 320
/// 只有 available 更小时才收缩，不用 available 铺满（否则气泡会被撑宽）。
const POLL_W: f32 = 320.0;
/// 选择界面行的左右内边距。
const ROW_PAD_X: f32 = 4.0;
/// 选择界面行的上下内边距。
const ROW_PAD_Y: f32 = 2.0;
/// 选择界面行之间。
const OPTION_GAP_SELECT: f32 = 2.0;
/// 结果界面行之间。
const OPTION_GAP_RESULT: f32 = 6.0;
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
    let poll_title = crate::i18n::tr("Poll", "投票");
    let question = if poll.question.trim().is_empty() {
        poll_title.as_str()
    } else {
        poll.question.trim()
    };
    paragraph(ui, 0.0, width, question, 14.0, theme::text_primary(), true);

    // 描述。
    // -mt-1 把问题自身的 mb-2 吃掉 4pt，所以这里先补 4pt、再用 8pt 收尾。
    if !poll.description.trim().is_empty() {
        ui.add_space(4.0);
        paragraph(
            ui,
            0.0,
            width,
            poll.description.trim(),
            12.0,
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
    } else {
        selection_view(ui, msg_id, poll, width);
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
    has_voted(poll)
}

/// 当前是否可投票（单一判定函数，V1 要求 UI 只渲染不自行推断）。
///
/// 条件是「有 chatId + messageId、未关闭、无 vote_restriction_reason」。
/// 这里的 chat 上下文由调用方（会话页 / 线程页）保证，消息 id 是唯一能本地核实的一项：
/// `message_id <= 0`（示例数据 / 尚未落地的本地消息）一律视为没有投票上下文。
fn can_vote(poll: &PollMsg, message_id: i64) -> bool {
    if message_id <= 0 {
        return false;
    }
    if poll.closed {
        return false;
    }
    poll.vote_restriction.trim().is_empty()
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
        "pollVoteRestrictionReasonClosed" => {
            crate::i18n::tr("lng_polls_add_option_closed", "该投票已结束")
        }
        "pollVoteRestrictionReasonCountryRestricted" => crate::i18n::tr(
            "lng_polls_vote_restricted_countries",
            "只有指定国家/地区的用户可以投票",
        ),
        "pollVoteRestrictionReasonMembershipRequired" => crate::i18n::tr(
            "lng_polls_vote_restricted_subscribers_recent",
            "只有加入超过 24 小时的成员可以投票",
        ),
        "pollVoteRestrictionReasonScheduled" => {
            crate::i18n::tr("content.pollScheduled", "定时消息发送后才能投票")
        }
        "pollVoteRestrictionReasonYetUnsent" => {
            crate::i18n::tr("content.pollYetUnsent", "消息发送后才能投票")
        }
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
        return crate::i18n::tr("lng_polls_votes_none", "暂无投票");
    }
    let template = crate::i18n::tr("lng_polls_votes_count", "共 {count} 票");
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
        "匿名投票".to_owned()
    } else {
        "公开投票".to_owned()
    });
    if is_quiz(poll) {
        meta.push("测验".to_owned());
    }
    if poll.closed {
        meta.push("已结束".to_owned());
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
            &crate::i18n::tr_own("暂无选项"),
            12.0,
            theme::text_muted(),
            false,
        );
    }

    for (index, option) in poll.options.iter().enumerate() {
        if index > 0 {
            ui.add_space(OPTION_GAP_SELECT);
        }
        let is_selected = selected.contains(&(index as i32));
        if selection_row(ui, msg_id, poll, option, is_selected, votable, width) && votable {
            // 已选再点取消；多选切成员；单选直接替换。
            if is_selected {
                selected.retain(|id| *id != index as i32);
            } else {
                if !multiple {
                    selected.clear();
                }
                selected.push(index as i32);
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
    // 选项右侧若有媒体（图片 / 贴纸 / 链接 / 位置），文字宽度要给它让位。
    let thumb_w = if option.media.is_some() {
        POLL_THUMB + CHECKBOX_GAP
    } else {
        0.0
    };
    let text_w = (width - ROW_PAD_X * 2.0 - CHECKBOX - CHECKBOX_GAP - thumb_w).max(40.0);
    let galley = ui.painter().layout(
        text,
        FontId::proportional(OPTION_TEXT_SIZE),
        theme::text_primary(),
        text_w,
    );
    let content_h = galley
        .size()
        .y
        .max(CHECKBOX)
        .max(if option.media.is_some() {
            POLL_THUMB
        } else {
            0.0
        });
    let height = content_h + ROW_PAD_Y * 2.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let painter = ui.painter();
    // V6：hover 底色与行同圆角（rounded-md = 6），并且只画在行矩形里。
    if votable && response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(6), row_hover());
    }
    // 勾选框：垂直位置对齐首行文字。
    let checkbox = Rect::from_min_size(
        Pos2::new(rect.left() + ROW_PAD_X, rect.top() + ROW_PAD_Y + 2.0),
        Vec2::splat(CHECKBOX),
    );
    // 单选圆形（rounded-full = 边长一半），多选 rounded-[5px]。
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
    painter.galley(
        Pos2::new(
            rect.left() + ROW_PAD_X + CHECKBOX + CHECKBOX_GAP,
            rect.top() + ROW_PAD_Y + (content_h - galley.size().y) * 0.5,
        ),
        galley,
        theme::text_primary(),
    );
    // 右侧缩略图（48×48，贴行顶）。
    if let Some(media) = option.media.as_ref() {
        let thumb_rect = Rect::from_min_size(
            Pos2::new(
                rect.right() - ROW_PAD_X - POLL_THUMB,
                rect.top() + ROW_PAD_Y,
            ),
            Vec2::splat(POLL_THUMB),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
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
    let label = crate::i18n::tr("lng_polls_submit_votes", "投票");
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
    for (index, option) in poll.options.iter().enumerate() {
        if index > 0 {
            ui.add_space(OPTION_GAP_RESULT);
        }
        // 进度条首帧从 0 长到 percent 宽度
        let anim = bar_anim(ui, msg_id, index);
        let mark = marks.get(index).copied().unwrap_or(Mark::None);
        result_row(ui, option, mark, width, anim);
    }
}

/// 画一行结果：左列百分比 + 自己对勾，右列选项文字 + 进度条。
fn result_row(ui: &mut Ui, option: &PollOption, mark: Mark, width: f32, anim: f32) {
    let percent = option.percent.clamp(0, 100);
    let percent_galley = ui.painter().layout_no_wrap(
        format!("{percent}%"),
        FontId::proportional(PERCENT_SIZE),
        theme::text_faint(),
    );
    // 左列宽度取「百分比文字」和「标记图标」的较大者：两行都左对齐。
    let left_w = percent_galley.size().x.max(MARK);
    let gap = CHECKBOX_GAP;
    // 选项右侧有媒体时给它留 48pt（结果视图同样保留）。
    let thumb_w = if option.media.is_some() {
        POLL_THUMB + CHECKBOX_GAP
    } else {
        0.0
    };
    let right_w = (width - left_w - gap - thumb_w).max(40.0);
    let text_galley = ui.painter().layout(
        option_text(option),
        FontId::proportional(OPTION_TEXT_SIZE),
        theme::text_primary(),
        right_w,
    );
    // 左列高度：百分比行 + 标记（CheckCircle 用 -mt-0.5 贴上去）。
    let badge = result_badge(option, mark);
    let left_h = percent_galley.size().y
        + if badge.is_some() {
            (MARK - 2.0).max(0.0)
        } else {
            0.0
        };
    let right_h = text_galley.size().y + BAR_GAP + BAR_H;
    let height = left_h.max(right_h).max(if option.media.is_some() {
        POLL_THUMB
    } else {
        0.0
    });
    let (rect, _response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    // 右侧缩略图（48×48，贴行顶，与 结果视图一致）。
    // 必须在拿 `painter` 之前画：它会再借一次 `ui`（`new_child`），
    // 与 `ui.painter()` 的不可变借用冲突。
    if let Some(media) = option.media.as_ref() {
        let thumb_rect = Rect::from_min_size(
            Pos2::new(rect.right() - POLL_THUMB, rect.top()),
            Vec2::splat(POLL_THUMB),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(thumb_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        poll_media_thumb(&mut child, media);
    }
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
    painter.galley(
        Pos2::new(text_x, rect.top()),
        text_galley.clone(),
        theme::text_primary(),
    );
    // 进度条：与选项文字左对齐，轨道 gray-200，填充链接蓝，宽度 = percent% * 动画进度。
    let bar = Rect::from_min_size(
        Pos2::new(text_x, rect.top() + text_galley.size().y + BAR_GAP),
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

/// 顶部媒体：图片 / 视频封面 / 贴纸 / 链接预览 / 位置。
///
/// 布局 + `rounded-lg`：
/// - 图片类按**原始宽高比**收进卡片宽度，最高不超过 `POLL_MEDIA_MAX_H`；
/// - 视频封面右上角叠一个播放角标；
/// - 链接画成「站点名 + 标题」两行小卡片，位置画成「定位图标 + 文案」一行；
/// - 贴纸 / 文件 / 音频退化成「图标 + 名字」一行，保持卡片高度稳定。
fn poll_media_top(ui: &mut Ui, msg_id: i64, media: &PollMediaItem, width: f32, bleed: f32) {
    match media.kind {
        PollMediaKind::Photo
        | PollMediaKind::Video
        | PollMediaKind::Animation
        | PollMediaKind::Sticker => {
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
        PollMediaKind::Link => {
            // 链接：标题一行 + 描述一行，整块可点由上层气泡的链接处理接管，
            // 这里只画静态信息（点击目标在 text.rs 的连接实体里）。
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
            let _ = height;
        }
        PollMediaKind::Location => {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let icon = Rect::from_min_size(ui.cursor().min, Vec2::splat(14.0));
                icons::paint(ui, Icon::MapPin, icon, theme::error());
                ui.add_space(14.0);
                let text = if media.location_text.trim().is_empty() {
                    crate::i18n::tr("AttachLocation", "位置")
                } else {
                    media.location_text.clone()
                };
                paragraph(
                    ui,
                    0.0,
                    (width - 18.0).max(40.0),
                    &text,
                    13.0,
                    theme::text_primary(),
                    false,
                );
            });
        }
        // 音频 / 文件：一行「图标 + 名字」（卡片顶部不画完整文件行，避免比问题还高）。
        PollMediaKind::Audio | PollMediaKind::Document => {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let icon = Rect::from_min_size(ui.cursor().min, Vec2::splat(14.0));
                let kind = if matches!(media.kind, PollMediaKind::Audio) {
                    Icon::Music
                } else {
                    Icon::FileText
                };
                icons::paint(ui, kind, icon, theme::link());
                ui.add_space(14.0);
                let name = if media.file_name.trim().is_empty() {
                    crate::i18n::tr("AttachFile", "文件")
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

/// 点击投票媒体：交给 App 打开查看器 / 播放器。
///
/// 视频与动图要打开的是**视频文件**（`file_id`），不是封面缩略图；其余用缩略图句柄。
fn emit_poll_media_click(ui: &mut Ui, msg_id: i64, media: &PollMediaItem) {
    let playable = matches!(media.kind, PollMediaKind::Video | PollMediaKind::Animation);
    let file_id = if playable && media.file_id > 0 {
        media.file_id
    } else {
        media.photo.as_ref().map(|photo| photo.file_id).unwrap_or(0)
    };
    if file_id <= 0 {
        crate::ui::components::toast::info(crate::i18n::tr_own("该媒体暂不可打开"));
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
        PollMediaKind::Photo
        | PollMediaKind::Video
        | PollMediaKind::Animation
        | PollMediaKind::Sticker => {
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

/// 选项显示文案（空白选项给占位，避免画出空行看不见）。
fn option_text(option: &PollOption) -> String {
    let text = option.text.trim();
    if text.is_empty() {
        crate::i18n::tr("OptionHint", "选项").to_owned()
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
    // 悬停提示是拼接串（"公开投票 · 测验 · 已结束"），逐段走 tr_own 才能命中分片映射。
    let meta = meta_text(poll)
        .split(" · ")
        .map(crate::i18n::tr_own)
        .collect::<Vec<_>>()
        .join(" · ");
    let _ = response.on_hover_text(meta);

    if !shows_revote(poll, msg_id, show_results) {
        return;
    }
    let label = crate::i18n::tr("content.revote", "重新投票");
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

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    fn poll_view(id: i64, poll: PollMsg) -> MessageView {
        let mut view = MessageView::default();
        view.id = id;
        view.content = MessageContent::Poll(poll);
        view
    }

    fn sample_poll() -> PollMsg {
        PollMsg {
            question: "周四评审几点开始？".to_owned(),
            description: String::new(),
            options: vec![
                PollOption {
                    text: "14:00".to_owned(),
                    voter_count: 5,
                    percent: 45,
                    chosen: false,
                    ..Default::default()
                },
                PollOption {
                    text: "15:00".to_owned(),
                    voter_count: 6,
                    percent: 55,
                    chosen: true,
                    ..Default::default()
                },
                PollOption {
                    text: "改到周五".to_owned(),
                    voter_count: 0,
                    percent: 0,
                    chosen: false,
                    ..Default::default()
                },
            ],
            total_voters: 11,
            closed: false,
            anonymous: true,
            kind: "pollTypeRegular".to_owned(),
            ..Default::default()
        }
    }

    /// 在 700pt 宽的父 Ui 里量卡片实际占宽。
    fn card_width(msg: &MessageView) -> f32 {
        let mut width = 0.0;
        egui::__run_test_ui(|ui| {
            ui.allocate_ui_with_layout(Vec2::new(700.0, 0.0), Layout::top_down(Align::Min), |ui| {
                let start = ui.min_rect().min.x;
                assert!(draw(ui, msg));
                width = ui.min_rect().max.x - start;
            });
        });
        width
    }

    #[test]
    fn poll_owns_only_poll_messages() {
        let msg = poll_view(1, sample_poll());
        egui::__run_test_ui(|ui| {
            assert!(draw(ui, &msg));
            let mut text = MessageView::default();
            text.content = MessageContent::Unsupported("messageText".to_owned());
            assert!(!draw(ui, &text));
        });
    }

    /// 顶部媒体：**保持原图宽高比**（不裁切的前提）+ 大图铺满卡片宽度。
    ///
    /// 1. 只「收进盒子」不「放大」时，竖图宽度只剩卡片一半，像缩略图悬在空白里；
    /// 2. 为了铺满宽度而忽略高度上限时，盒子比例会和原图不一致 —— `media_cache`
    ///    是 `Fit::Cover`，比例一错就必然裁掉画面（用户报的「显示不完全」）。
    #[test]
    fn poll_media_keeps_aspect_and_fills_width() {
        let width = POLL_W;
        // 竖图、横图、正方形、超大 4K 竖屏：比例都必须保住。
        for (w, h) in [
            (320, 379),
            (640, 480),
            (500, 500),
            (1080, 1920),
            // 真实数据：会话「12」那条投票的视频画面尺寸（见 pollMediaVideo 解析）。
            (1148, 1080),
        ] {
            let media = PollMediaItem {
                kind: PollMediaKind::Photo,
                width: w,
                height: h,
                ..Default::default()
            };
            let size = poll_media_size(&media, width);
            let src_ratio = w as f32 / h as f32;
            let out_ratio = size.x / size.y.max(f32::EPSILON);
            assert!(
                (src_ratio - out_ratio).abs() / src_ratio < 0.01,
                "{w}x{h} 宽高比必须保持（原 {} → 盒子 {}），否则 Cover 会裁切画面",
                src_ratio,
                out_ratio
            );
            assert!(
                size.y <= POLL_MEDIA_MAX_H + 0.25,
                "{w}x{h} 高度不能超过上限，实际 {}",
                size.y
            );
            // 铺满卡片宽度只在「放大后高度仍不超上限」时发生；高度触顶的竖图
            // 按高度封顶等比缩小（比例已经保住，不会裁切），此时宽度自然小于卡片。
            let grow = width / (w as f32);
            let would_fill = w >= width as i32 && (h as f32) * grow <= POLL_MEDIA_MAX_H;
            if would_fill {
                assert!(
                    (size.x - width).abs() <= 0.5,
                    "{w}x{h} 应铺满卡片宽度 {width}，实际 {}",
                    size.x
                );
            } else {
                // 没铺满时高度必须正好触顶（否则就是白白留了空白）。
                assert!(
                    (size.y - POLL_MEDIA_MAX_H).abs() <= 0.5,
                    "{w}x{h} 未铺满宽度时应由高度上限决定，实际高 {}",
                    size.y
                );
            }
        }
        // 宽高未知：按 4:3 兜底，仍然是满宽。
        let unknown = PollMediaItem::default();
        let size = poll_media_size(&unknown, width);
        assert!((size.x - width).abs() <= 0.5);
        // 小图同样铺满宽度（不铺满会让同一列表里
        // 媒体大小飘忽），但比例仍然保持。
        let small = PollMediaItem {
            width: 160,
            height: 120,
            ..Default::default()
        };
        let small_size = poll_media_size(&small, width);
        assert!(
            (small_size.x - width).abs() <= 0.5,
            "小图也应铺满卡片宽度，实际 {}",
            small_size.x
        );
        let small_ratio = 160.0 / 120.0;
        assert!(
            (small_size.x / small_size.y - small_ratio).abs() < 0.01,
            "放大也要保持 4:3"
        );
    }

    #[test]
    fn poll_card_keeps_fixed_width() {
        // 父 Ui 很宽时卡片仍是 320，不被 available 撑满；父 Ui 窄时收缩。
        let msg = poll_view(1, sample_poll());
        assert!(
            (card_width(&msg) - POLL_W).abs() <= 2.0,
            "宽 {}",
            card_width(&msg)
        );
        let mut narrow = 0.0;
        egui::__run_test_ui(|ui| {
            ui.allocate_ui_with_layout(Vec2::new(280.0, 0.0), Layout::top_down(Align::Min), |ui| {
                let start = ui.min_rect().min.x;
                assert!(draw(ui, &msg));
                narrow = ui.min_rect().max.x - start;
            });
        });
        assert!(narrow <= 282.0, "窄父 Ui 下未收缩：{narrow}");
    }

    #[test]
    fn empty_poll_still_draws() {
        let msg = poll_view(2, PollMsg::default());
        assert!(card_width(&msg) > 0.0);
    }

    /// 选择界面 / 结果界面的判定必须保持一致：
    /// 已关闭 → 结果；重新投票中 → 选择；其余看自己有没有投过票。
    #[test]
    fn show_results_matches_web_show_results() {
        let mut poll = sample_poll();
        // 未投票 + 未关闭 → 选择界面
        poll.options
            .iter_mut()
            .for_each(|option| option.chosen = false);
        assert!(!show_results(&poll, false));
        // 已投票 → 结果界面
        poll.options[1].chosen = true;
        assert!(show_results(&poll, false));
        // 重新投票中 → 回到选择界面（即使自己投过票）
        assert!(!show_results(&poll, true));
        // 已关闭 → 永远是结果界面，重新投票状态也不影响
        poll.closed = true;
        assert!(show_results(&poll, false));
        assert!(show_results(&poll, true));
    }

    /// `can_vote` 的拒绝分支（V1 要求允许 / 拒绝两侧都有单测）。
    #[test]
    fn can_vote_rejects_each_reason_and_allows_clean_poll() {
        let poll = sample_poll();
        // 允许分支
        assert!(can_vote(&poll, 42));
        // 拒绝：没有消息上下文
        assert!(!can_vote(&poll, 0));
        assert!(!can_vote(&poll, -1));
        // 拒绝：已关闭
        let mut closed = sample_poll();
        closed.closed = true;
        assert!(!can_vote(&closed, 42));
        // 拒绝：每一种 vote_restriction_reason
        for reason in [
            "pollVoteRestrictionReasonClosed",
            "pollVoteRestrictionReasonCountryRestricted",
            "pollVoteRestrictionReasonMembershipRequired",
            "pollVoteRestrictionReasonScheduled",
            "pollVoteRestrictionReasonYetUnsent",
            "pollVoteRestrictionReasonOther",
        ] {
            let mut restricted = sample_poll();
            restricted.vote_restriction = reason.to_owned();
            assert!(!can_vote(&restricted, 42), "{reason} 应拒绝投票");
        }
    }

    /// 5 种 pollVoteRestrictionReason 各有自己的文案，不能都落成同一句。
    #[test]
    fn restriction_text_maps_each_reason() {
        let texts = [
            "pollVoteRestrictionReasonClosed",
            "pollVoteRestrictionReasonCountryRestricted",
            "pollVoteRestrictionReasonMembershipRequired",
            "pollVoteRestrictionReasonScheduled",
            "pollVoteRestrictionReasonYetUnsent",
        ]
        .iter()
        .map(|reason| {
            let mut poll = sample_poll();
            poll.vote_restriction = (*reason).to_owned();
            let text = restriction_text(&poll).unwrap_or_else(|| panic!("{reason} 应有文案"));
            assert!(!text.trim().is_empty());
            text
        })
        .collect::<Vec<_>>();
        // 任意两种原因不能撞成同一句（撞了说明 match 分支写错）。
        for (i, left) in texts.iter().enumerate() {
            for right in texts.iter().skip(i + 1) {
                assert_ne!(left, right);
            }
        }
        // 没有限制原因时不出文案（可投票 → 走按钮分支，不显示说明）。
        assert!(restriction_text(&sample_poll()).is_none());
    }

    /// 「重新投票」只在 hasVoted && allow_revoting && canVote && 结果可见时出现。
    #[test]
    fn revote_visibility_follows_web_condition() {
        // 结果可见 = 自己投过票（或已关闭），这里用未关闭 + 已投票的状态。
        let visible = |poll: &PollMsg, message_id: i64| {
            shows_revote(poll, message_id, show_results(poll, false))
        };
        let mut poll = sample_poll();
        poll.allow_revoting = true;
        // 已投票 + 允许重投 + 可投票 + 结果可见 → 显示
        assert!(visible(&poll, 42));
        // 不允许重投
        poll.allow_revoting = false;
        assert!(!visible(&poll, 42));
        // 已关闭（结果可见但不可投票）
        poll.allow_revoting = true;
        poll.closed = true;
        assert!(!visible(&poll, 42));
        // 没有投票限制但自己没投过票
        let mut open = sample_poll();
        open.allow_revoting = true;
        open.options
            .iter_mut()
            .for_each(|option| option.chosen = false);
        assert!(!visible(&open, 42));
        // 有 vote_restriction_reason（可投但受限）
        let mut restricted = sample_poll();
        restricted.allow_revoting = true;
        restricted.vote_restriction = "pollVoteRestrictionReasonCountryRestricted".to_owned();
        assert!(!visible(&restricted, 42));
        // 没有消息上下文
        assert!(!visible(&sample_poll(), 0));
        // 重新投票中（选择界面）→ 结果不可见，按钮也不该冒出来
        assert!(!shows_revote(
            &sample_poll(),
            42,
            show_results(&sample_poll(), true)
        ));
    }

    #[test]
    fn quiz_marks_reveal_correct_and_wrong() {
        let mut poll = sample_poll();
        poll.kind = "pollTypeQuiz".to_owned();
        poll.closed = true;
        // 正确答案来自选项自身的 correct 标记（与票数无关）；这里 15:00（下标 1）是答案
        poll.options[1].correct = true;
        poll.options[0].chosen = true;
        poll.options[1].chosen = false;
        let marks = quiz_marks(&poll, true);
        assert_eq!(marks[1], Mark::Correct);
        assert_eq!(marks[0], Mark::Wrong);

        // 自己选中的就是正确项：只打勾
        poll.options[0].chosen = false;
        poll.options[1].chosen = true;
        let marks = quiz_marks(&poll, true);
        assert_eq!(marks[1], Mark::Correct);
        assert_eq!(marks[0], Mark::None);

        // 未结束且自己没投票：不揭示答案
        let mut open = sample_poll();
        open.kind = "pollTypeQuiz".to_owned();
        open.closed = false;
        open.options[1].correct = true;
        open.options
            .iter_mut()
            .for_each(|option| option.chosen = false);
        assert_eq!(quiz_marks(&open, true), vec![Mark::None; 3]);

        // 已结束但答案未揭晓（correct 全 false）：不标记，绝不靠票数猜
        let mut no_correct = sample_poll();
        no_correct.kind = open.kind.clone();
        no_correct.closed = true;
        assert!(no_correct.options.iter().all(|option| !option.correct));
        assert_eq!(quiz_marks(&no_correct, true), vec![Mark::None; 3]);

        // 普通投票没有对/错标记
        assert_eq!(quiz_marks(&sample_poll(), false), vec![Mark::None; 3]);
    }

    /// 有真实 `correct` 字段时必须以它为准，不能用「票数最高」猜：
    /// 这里 14:00 只有 5 票、15:00 有 6 票，但正确项是 14:00。
    #[test]
    fn quiz_marks_prefer_correct_field_over_vote_count() {
        let mut poll = sample_poll();
        poll.kind = "pollTypeQuiz".to_owned();
        poll.closed = true;
        poll.options[0].correct = true;
        poll.options[1].correct = false;
        poll.options[0].chosen = false;
        poll.options[1].chosen = true;
        let marks = quiz_marks(&poll, true);
        assert_eq!(
            marks[0],
            Mark::Correct,
            "correct=true 的选项必须是正确答案，而不是票数最高的那个"
        );
        assert_eq!(marks[1], Mark::Wrong, "自己选的错误项要打叉");

        // 多选题：多个 correct 同时打勾
        poll.options[2].correct = true;
        poll.options[2].chosen = true;
        let marks = quiz_marks(&poll, true);
        assert_eq!(marks[0], Mark::Correct);
        assert_eq!(marks[2], Mark::Correct);
        assert_eq!(marks[1], Mark::Wrong);
    }

    #[test]
    fn meta_text_lists_flags() {
        let poll = sample_poll();
        assert_eq!(meta_text(&poll), "匿名投票");
        let mut quiz = sample_poll();
        quiz.kind = "pollTypeQuiz".to_owned();
        quiz.closed = true;
        quiz.anonymous = false;
        assert_eq!(meta_text(&quiz), "公开投票 · 测验 · 已结束");
    }

    #[test]
    fn bar_anim_runs_once_and_finishes() {
        let mut samples = Vec::new();
        egui::__run_test_ui(|ui| {
            samples.push(bar_anim(ui, 9, 0));
            samples.push(bar_anim(ui, 9, 0));
        });
        assert!(samples.iter().all(|t| (0.0..=1.0).contains(t)));
    }
}
